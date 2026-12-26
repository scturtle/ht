//! Core runtime mounted into the existing client loop, not a second TUI.
mod app_layout;
mod copy;
mod effects;
mod endpoint;
pub(in crate::client) mod input;
mod metadata;
mod methods;
mod model;
mod organization;
mod organization_actions;
mod projection;
#[cfg(test)]
mod scrollback_tests;
mod session;
mod shared;
mod tab_layout;
#[cfg(test)]
mod tests;
mod transport;
pub(in crate::client) mod view;
mod wake;
mod writer;

use super::events::{CoreCommand, CoreEvent, LoopEvent};
#[cfg(test)]
pub(in crate::client) use endpoint::test_support;
#[cfg(test)]
use endpoint::InputBatch;
use endpoint::WorkerCommand;
pub(super) use endpoint::{EndpointHandle, SendError};
pub(super) use session::Session;
use std::{
    io,
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[derive(Clone)]
pub(super) struct Options {
    pub binary: PathBuf,
    pub home: PathBuf,
    /// Socket override for `HC_SOCKET` or an isolated session. Otherwise the
    /// relay resolves the default Core endpoint exactly as the App does.
    pub socket: Option<PathBuf>,
    /// A private session owns its Core end to end and isolates its state dirs.
    pub isolate: bool,
    pub client_id: Option<String>,
}
fn presentation_identity(
    explicit: Option<String>,
    terminal: Option<String>,
) -> io::Result<Option<String>> {
    use sha2::Digest;
    if let Some(id) = explicit {
        if id.is_empty()
            || id.len() > 96
            || !id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "HERDR_CORE_CLIENT_ID requires 1..96 ASCII letters, digits, '-' or '_'",
            ));
        }
        return Ok(Some(id));
    }
    Ok(terminal.map(|name| format!("tty-{:x}", sha2::Sha256::digest(name.as_bytes()))))
}
/// `hc`'s socket for a session: `$XDG_RUNTIME_DIR/herdr-core/<session>.sock`.
///
/// Falling back to the state directory keeps the client usable where no runtime
/// directory is exported, without giving it a socket of its own.
fn session_socket(session: &str) -> io::Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            crate::config::state_dir()
                .join("core-client-v1")
                .join("run")
        });
    let dir = runtime.join("herdr-core");
    std::fs::create_dir_all(&dir)?;
    Ok(dir.join(format!("{session}.sock")))
}

fn selected_socket(
    explicit: Option<PathBuf>,
    session: &str,
    isolate: bool,
) -> io::Result<Option<PathBuf>> {
    if let Some(socket) = explicit {
        if isolate {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "HC_SOCKET cannot be combined with --core-session; unset HC_SOCKET to select a private session",
            ));
        }
        if socket.as_os_str().is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "HC_SOCKET must not be empty",
            ));
        }
        return Ok(Some(socket));
    }
    if isolate {
        session_socket(session).map(Some)
    } else {
        Ok(None)
    }
}

impl Options {
    pub fn from_environment() -> io::Result<Self> {
        let binary = std::env::var_os("HERDR_CORE_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("herdr-core"));
        // An explicit `--core-home` argument, or the default state directory. The
        // environment never moves it, so no enclosing process can retarget us.
        let home = crate::session::data_dir();
        let isolate = crate::session::core_session_is_private();
        let socket = selected_socket(
            std::env::var_os("HC_SOCKET").map(PathBuf::from),
            &crate::session::core_session(),
            isolate,
        )?;
        let explicit = match std::env::var("HERDR_CORE_CLIENT_ID") {
            Ok(id) => Some(id),
            Err(std::env::VarError::NotPresent) => None,
            Err(e) => return Err(io::Error::new(io::ErrorKind::InvalidInput, e)),
        };
        let client_id =
            presentation_identity(explicit, crate::platform::client_terminal_identity())?;
        Ok(Self {
            binary,
            home,
            socket,
            isolate,
            client_id,
        })
    }
}

pub(super) fn prepare(
    options: Options,
    size: crate::protocol::SurfaceSize,
    cells: (u32, u32),
    config: &crate::config::Config,
) -> io::Result<Box<Session>> {
    let mut session = Session::connect(options, size, cells, config)?;
    session.seed_private_layout()?;
    Ok(Box::new(session))
}

/// How long a lost Core connection is retried before the TUI gives up.
const RECONNECT_WINDOW: Duration = Duration::from_secs(30);
/// Bounded exponential backoff between recovery probes.
fn reconnect_delay(attempt: u32) -> Duration {
    Duration::from_millis(100u64 << attempt.min(4))
}

fn should_wait_for_work(worked: bool, session: &Session) -> bool {
    !worked && !session.dirty && !session.snapshot_dirty
}

fn recoverable(error: &io::Error) -> bool {
    !matches!(
        error.kind(),
        io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
    )
}

/// Coalesce host state while discarding input addressed to the previous Core.
fn drain_input(
    session: &mut Session,
    receiver: &mpsc::Receiver<WorkerCommand>,
    queued: &AtomicUsize,
) -> usize {
    let mut dropped = 0;
    while let Ok(command) = receiver.try_recv() {
        match command {
            WorkerCommand::Input(batch) => {
                let batch = std::mem::take(&mut *batch.lock().unwrap_or_else(|e| e.into_inner()));
                queued.fetch_sub(batch.bytes, Ordering::AcqRel);
                dropped += session.retain_host(batch.messages);
            }
            // Dropping the acknowledgement releases the exiting client; the
            // dead connection cannot save anything on its behalf.
            WorkerCommand::Detach(_) => {}
        }
    }
    dropped
}

/// Deliver adapter output through the existing client event loop.
fn emit(events: &tokio::sync::mpsc::Sender<LoopEvent>, message: CoreEvent) -> io::Result<()> {
    events
        .blocking_send(LoopEvent::Core(Box::new(message)))
        .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "client stopped"))
}

/// Drive one connection until a client-initiated end (Ok) or a failure (Err).
fn run_connection(
    session: &mut Session,
    receiver: &mpsc::Receiver<WorkerCommand>,
    queued: &AtomicUsize,
    stopped: &AtomicBool,
    events: &tokio::sync::mpsc::Sender<LoopEvent>,
) -> io::Result<()> {
    let wake = session.core.worker_wake();
    wake.bind_current();
    while !stopped.load(Ordering::Acquire) {
        for message in session.publish()? {
            emit(events, message)?;
        }
        if session.is_closed() {
            // Last-pane closure leaves the TUI, but never stops Core.
            return Ok(());
        }
        let mut worked = false;
        match receiver.try_recv() {
            Ok(WorkerCommand::Input(batch)) => {
                worked = true;
                let batch = std::mem::take(
                    &mut *batch
                        .lock()
                        .map_err(|_| io::Error::other("Core input batch poisoned"))?,
                );
                queued.fetch_sub(batch.bytes, Ordering::AcqRel);
                let mut messages = batch.messages.into_iter();
                while let Some(command) = messages.next() {
                    let replies = session.command(command).inspect_err(|_| {
                        session.retain_host(messages.by_ref());
                    })?;
                    for reply in replies {
                        emit(events, reply)?;
                    }
                    if session.is_closed() {
                        break;
                    }
                }
            }
            Ok(WorkerCommand::Detach(saved)) => {
                // A failed preference save must not recover a relay the user is leaving.
                match session.save() {
                    Ok(()) => {
                        let _ = saved.send(());
                    }
                    Err(error) => {
                        tracing::warn!(%error, "failed to save presentation preferences on detach")
                    }
                }
                return Ok(());
            }
            Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
            Err(mpsc::TryRecvError::Empty) => {}
        }
        // Bound output work so busy programs cannot starve UI input/publication.
        for _ in 0..128 {
            let Some(frame) = session.core.poll()? else {
                break;
            };
            worked = true;
            for message in session.consume(frame)? {
                emit(events, message)?;
            }
        }
        if should_wait_for_work(worked, session) {
            // Reader, writer, commands and stop retain a wake token.
            wake.wait(session.wait_deadline());
        }
    }
    Ok(())
}

/// Reconnect through hc, discarding input addressed to the old connection.
fn recover_connection(
    session: &mut Session,
    receiver: &mpsc::Receiver<WorkerCommand>,
    queued: &AtomicUsize,
    stopped: &AtomicBool,
    wake: &wake::Wake,
    error: io::Error,
) -> io::Result<()> {
    let cause = error.to_string();
    let mut dropped = drain_input(session, receiver, queued);
    let started = Instant::now();
    let mut attempt = 0;
    loop {
        if stopped.load(Ordering::Acquire) || started.elapsed() >= RECONNECT_WINDOW {
            return Err(error);
        }
        let until = Instant::now() + reconnect_delay(attempt);
        while !stopped.load(Ordering::Acquire) && Instant::now() < until {
            dropped += drain_input(session, receiver, queued);
            wake.wait(Some(until));
        }
        if stopped.load(Ordering::Acquire) {
            return Err(error);
        }
        attempt += 1;
        match session.resume(|session| dropped += drain_input(session, receiver, queued)) {
            Ok(()) => {
                tracing::info!(
                    error = %cause,
                    dropped,
                    "Core connection recovered; delivered images are not re-sent"
                );
                return Ok(());
            }
            Err(resume) if !recoverable(&resume) => return Err(resume),
            Err(resume) => {
                tracing::debug!(attempt, error = %resume, "Core recovery probe failed");
            }
        }
    }
}

pub(super) fn start(
    mut session: Box<Session>,
    events: &tokio::sync::mpsc::Sender<LoopEvent>,
) -> io::Result<EndpointHandle> {
    let (endpoint, receiver) = EndpointHandle::channel(session.core.worker_wake());
    let wake = endpoint.wake.clone();
    let queued = endpoint.queued.clone();
    let stopped = endpoint.stopped.clone();
    let events = events.clone();
    std::thread::Builder::new()
        .name("core-endpoint".into())
        .spawn(move || {
            wake.bind_current();
            let result = loop {
                match run_connection(&mut session, &receiver, &queued, &stopped, &events) {
                    Ok(()) => break Ok(()),
                    Err(lost) if !recoverable(&lost) => break Err(lost),
                    Err(lost) => {
                        if let Err(failed) = recover_connection(
                            &mut session,
                            &receiver,
                            &queued,
                            &stopped,
                            &wake,
                            lost,
                        ) {
                            break Err(failed);
                        }
                    }
                }
            };
            endpoint::finish_worker(&stopped, &events, result);
            // Dropping only the relay leaves Core's holders and programs alive.
        })?;
    Ok(endpoint)
}

#[cfg(test)]
mod reconnect_tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    #[test]
    fn retry_backoff_is_bounded_and_monotonic() {
        let delays = (0..8).map(reconnect_delay).collect::<Vec<_>>();
        assert_eq!(delays[0], Duration::from_millis(100));
        assert!(
            delays.windows(2).all(|pair| pair[0] <= pair[1]),
            "{delays:?} must not shrink"
        );
        // A retry loop must not turn into a long sleep that ignores the window.
        assert!(delays.iter().all(|d| *d <= Duration::from_millis(1600)));
        assert_eq!(delays[4], delays[7]);
    }

    #[test]
    fn an_outage_is_retried_but_a_missing_capability_is_not() {
        assert!(recoverable(&io::Error::from(io::ErrorKind::BrokenPipe)));
        assert!(recoverable(&io::Error::from(io::ErrorKind::UnexpectedEof)));
        assert!(recoverable(&io::Error::from(io::ErrorKind::TimedOut)));
        assert!(!recoverable(&io::Error::from(io::ErrorKind::Unsupported)));
        assert!(!recoverable(&io::Error::new(
            io::ErrorKind::InvalidInput,
            "bad identity"
        )));
    }

    #[test]
    fn recovery_discards_queued_input_and_releases_a_detaching_client() {
        let (sender, receiver) = mpsc::sync_channel(8);
        let queued = AtomicUsize::new(0);
        let (mut session, _) = session::test_session(1);
        for cols in [100, 72, 81] {
            let bytes = 10;
            queued.fetch_add(bytes, Ordering::AcqRel);
            sender
                .send(WorkerCommand::Input(Arc::new(Mutex::new(InputBatch {
                    messages: vec![
                        CoreCommand::Focus {
                            focused: cols != 81,
                        },
                        CoreCommand::Resize {
                            surface_size: crate::protocol::SurfaceSize { cols, rows: 22 },
                            cell_width_px: 9,
                            cell_height_px: 18,
                        },
                        CoreCommand::PaneInput {
                            pane_id: "p0".into(),
                            events: vec![crate::protocol::PaneInput::Paste("old input".into())],
                        },
                        CoreCommand::Action {
                            boot_id: session.model.boot.clone(),
                            request: Box::new(crate::actions::ActionRequest {
                                id: "old".into(),
                                action: crate::actions::Action::PaneFocusPrevious(()),
                            }),
                        },
                    ],
                    bytes,
                }))))
                .expect("queued batch");
        }
        let (saved, wait) = mpsc::channel();
        sender
            .send(WorkerCommand::Detach(saved))
            .expect("queued detach");

        let dropped = drain_input(&mut session, &receiver, &queued);
        assert_eq!(dropped, 6, "only user input and actions are discarded");
        assert_eq!((session.size.cols, session.size.rows), (81, 22));
        assert_eq!(session.cells, (9, 18));
        assert!(!session.focused);
        assert_eq!(queued.load(Ordering::Acquire), 0, "accounting must reset");
        assert_eq!(wait.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        assert!(receiver.try_recv().is_err(), "the queue must be empty");
    }
}
