//! Typed, bounded input queue between the UI and the Core adapter worker.
use super::wake;
use super::CoreCommand;
use crate::client::events::ClientLoopEvent;
use std::{
    io,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Arc, Mutex,
    },
    time::Instant,
};

#[derive(Default)]
pub(super) struct InputBatch {
    pub(super) messages: Vec<CoreCommand>,
    pub(super) bytes: usize,
}
pub(super) enum WorkerCommand {
    Input(Arc<Mutex<InputBatch>>),
    Detach(mpsc::Sender<()>),
}
/// UI-side handle to the adapter worker; sending here only queues typed messages.
pub(in crate::client) struct EndpointHandle {
    sender: mpsc::SyncSender<WorkerCommand>,
    pub(super) wake: Arc<wake::Wake>,
    pending: Option<Arc<Mutex<InputBatch>>>,
    pub(super) queued: Arc<AtomicUsize>,
    pub(super) stopped: Arc<AtomicBool>,
}
impl EndpointHandle {
    pub(super) fn channel(wake: Arc<wake::Wake>) -> (Self, mpsc::Receiver<WorkerCommand>) {
        let (sender, receiver) = mpsc::sync_channel(64);
        (
            Self {
                sender,
                wake,
                pending: None,
                queued: Arc::new(AtomicUsize::new(0)),
                stopped: Arc::new(AtomicBool::new(false)),
            },
            receiver,
        )
    }

    /// Once the worker stops, its exit event carries the outcome. Late input
    /// is ignored, even if it raced with the worker closing the input queue.
    pub(in crate::client) fn send(&mut self, message: CoreCommand) -> io::Result<bool> {
        if self.stopped.load(Ordering::Acquire) {
            return Ok(false);
        }
        match self.enqueue(message) {
            Ok(()) => Ok(true),
            Err(error) => {
                if self.stop() {
                    Err(error)
                } else {
                    Ok(false)
                }
            }
        }
    }

    fn enqueue(&mut self, message: CoreCommand) -> io::Result<()> {
        let bytes = message.queue_cost();
        if bytes > 1024 * 1024 {
            return Err(io::Error::other("Core input exceeds 1 MiB"));
        }
        self.queued
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
                n.checked_add(bytes).filter(|n| *n <= 4 * 1024 * 1024)
            })
            .map_err(|_| io::Error::other("Core input queue exceeds 4 MiB"))?;
        if let Some(pending) = &self.pending {
            let mut batch = pending
                .lock()
                .map_err(|_| io::Error::other("Core input batch poisoned"))?;
            if !batch.messages.is_empty() && batch.bytes.saturating_add(bytes) <= 64 * 1024 {
                batch.messages.push(message);
                batch.bytes += bytes;
                drop(batch);
                self.wake.notify();
                return Ok(());
            }
        }
        let batch = Arc::new(Mutex::new(InputBatch {
            messages: vec![message],
            bytes,
        }));
        if self
            .sender
            .try_send(WorkerCommand::Input(batch.clone()))
            .is_err()
        {
            self.queued.fetch_sub(bytes, Ordering::AcqRel);
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "Core endpoint input queue full or closed",
            ));
        }
        self.pending = Some(batch);
        self.wake.notify();
        Ok(())
    }

    fn stop(&self) -> bool {
        if self.stopped.swap(true, Ordering::AcqRel) {
            return false;
        }
        self.wake.notify();
        true
    }
    /// Give the worker a bounded chance to save presentation preferences after
    /// consuming prior input. The handle's drop disconnects only the relay.
    pub(in crate::client) fn detach(&mut self, deadline: Instant) {
        if self.stopped.load(Ordering::Acquire) {
            return;
        }
        self.pending = None;
        let (saved, wait) = mpsc::channel();
        if self.sender.try_send(WorkerCommand::Detach(saved)).is_ok() {
            self.wake.notify();
            let _ = wait.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        }
    }
}
impl Drop for EndpointHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Publish the worker outcome after its final output and before dropping the
/// input receiver. If a UI send already failed, that failure owns the exit.
pub(super) fn finish_worker(
    stopped: &AtomicBool,
    events: &tokio::sync::mpsc::Sender<ClientLoopEvent>,
    result: io::Result<()>,
) {
    if !stopped.swap(true, Ordering::AcqRel) {
        let _ = events.blocking_send(ClientLoopEvent::CoreStopped(result));
    }
}

/// Tests use the real input queue and worker exit path.
#[cfg(test)]
pub(in crate::client) mod test_support {
    use super::*;

    pub(in crate::client) struct EndpointProbe {
        receiver: mpsc::Receiver<WorkerCommand>,
        queued: Arc<AtomicUsize>,
        stopped: Arc<AtomicBool>,
    }

    pub(in crate::client) fn endpoint() -> (EndpointHandle, EndpointProbe) {
        let (endpoint, receiver) = EndpointHandle::channel(Arc::default());
        let probe = EndpointProbe {
            receiver,
            queued: endpoint.queued.clone(),
            stopped: endpoint.stopped.clone(),
        };
        (endpoint, probe)
    }

    impl EndpointProbe {
        pub(in crate::client) fn drain(&self) -> Vec<CoreCommand> {
            let mut messages = Vec::new();
            while let Ok(command) = self.receiver.try_recv() {
                match command {
                    WorkerCommand::Input(batch) => {
                        let batch = std::mem::take(&mut *batch.lock().unwrap());
                        self.queued.fetch_sub(batch.bytes, Ordering::AcqRel);
                        messages.extend(batch.messages);
                    }
                    WorkerCommand::Detach(_) => panic!("unexpected detach while draining input"),
                }
            }
            messages
        }

        pub(in crate::client) fn finish(
            &self,
            events: &tokio::sync::mpsc::Sender<ClientLoopEvent>,
            result: io::Result<()>,
        ) {
            finish_worker(&self.stopped, events, result);
        }

        pub(in crate::client) fn is_stopped(&self) -> bool {
            self.stopped.load(Ordering::Acquire)
        }

        pub(in crate::client) fn acknowledge_detach(&self) {
            let command = self
                .receiver
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            let WorkerCommand::Input(batch) = command else {
                panic!("queued input must precede detach");
            };
            let batch = std::mem::take(&mut *batch.lock().unwrap());
            self.queued.fetch_sub(batch.bytes, Ordering::AcqRel);
            assert_eq!(batch.messages, vec![CoreCommand::Focus { focused: true }]);
            let command = self
                .receiver
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            let WorkerCommand::Detach(saved) = command else {
                panic!("expected detach after queued input");
            };
            assert!(!self.is_stopped(), "disconnect must wait for save");
            saved.send(()).unwrap();
        }
    }
}
