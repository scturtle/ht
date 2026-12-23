//! The UI's endpoint lifecycle. Core relay I/O and recovery live in `client::core`.
use super::{
    core::{EndpointHandle, SendError},
    events::{CoreCommand, LoopEvent},
};
use std::time::{Duration, Instant};

/// Owns the UI endpoint. Only fatal send failures revoke it.
pub(crate) struct EndpointConnection {
    endpoint: Option<EndpointHandle>,
    send_failure: Option<LoopEvent>,
}
impl EndpointConnection {
    pub(super) fn new(endpoint: EndpointHandle) -> Self {
        Self {
            endpoint: Some(endpoint),
            send_failure: None,
        }
    }
    pub(crate) fn is_connected(&self) -> bool {
        self.endpoint.is_some()
    }
    pub(super) fn send(&mut self, command: CoreCommand) -> bool {
        let Some(endpoint) = self.endpoint.as_mut() else {
            return false;
        };
        match endpoint.send(command) {
            Ok(sent) => sent,
            Err(SendError::Rejected(notice)) => {
                self.send_failure = Some(LoopEvent::Core(notice));
                false
            }
            Err(SendError::Failed(error)) => {
                self.endpoint = None;
                self.send_failure = Some(LoopEvent::CoreStopped(Err(error)));
                false
            }
        }
    }
    /// Handle a synchronous failure before waiting for more events. The UI
    /// cannot send into its own bounded event queue without risking deadlock.
    pub(super) fn take_send_failure(&mut self) -> Option<LoopEvent> {
        self.send_failure.take()
    }
}
impl Drop for EndpointConnection {
    fn drop(&mut self) {
        if let Some(endpoint) = self.endpoint.as_mut() {
            endpoint.detach(Instant::now() + Duration::from_millis(250));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{core::test_support::endpoint, events::CoreEvent};
    use std::io;

    #[test]
    fn clean_worker_stop_does_not_turn_late_input_into_failure() {
        let (endpoint, probe) = endpoint();
        let (events, mut receiver) = tokio::sync::mpsc::channel(1);
        probe.finish(&events, Ok(()));
        drop(probe);
        let mut connection = EndpointConnection::new(endpoint);
        // Late input can arrive before the UI handles the exit event.
        assert!(!connection.send(CoreCommand::Focus { focused: false }));
        assert!(connection.take_send_failure().is_none());
        assert!(matches!(
            receiver.try_recv(),
            Ok(LoopEvent::CoreStopped(Ok(())))
        ));
    }

    #[test]
    fn worker_failure_follows_its_final_output_and_keeps_the_original_error() {
        let (endpoint, probe) = endpoint();
        let (events, mut receiver) = tokio::sync::mpsc::channel(3);
        events
            .try_send(LoopEvent::Core(Box::new(CoreEvent::TerminalBell {
                count: 1,
            })))
            .unwrap();
        probe.finish(
            &events,
            Err(io::Error::new(io::ErrorKind::TimedOut, "writer deadline")),
        );
        probe.finish(&events, Ok(()));
        assert!(matches!(receiver.try_recv(), Ok(LoopEvent::Core(_))));
        let mut connection = EndpointConnection::new(endpoint);
        assert!(!connection.send(CoreCommand::Focus { focused: false }));
        assert!(connection.take_send_failure().is_none());
        let Ok(LoopEvent::CoreStopped(Err(error))) = receiver.try_recv() else {
            panic!("expected the worker's original failure event");
        };
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(error.to_string(), "writer deadline");
        assert!(receiver.try_recv().is_err());
        assert!(probe.drain().is_empty());
    }

    fn paste(bytes: usize) -> CoreCommand {
        CoreCommand::PaneInput {
            pane_id: "terminal".into(),
            events: vec![crate::protocol::PaneInput::Paste("a".repeat(bytes))],
        }
    }

    #[test]
    fn paste_limits_reject_whole_commands_without_stopping_the_worker() {
        let (endpoint, probe) = endpoint();
        let mut connection = EndpointConnection::new(endpoint);
        let mib = 1024 * 1024;
        assert!(connection.send(paste(1)));
        assert!(connection.send(paste(5 * mib)));
        for (bytes, reason) in [(2 * mib, "pending"), (64 * mib + 1, "64 MiB")] {
            assert!(!connection.send(paste(bytes)));
            let Some(LoopEvent::Core(event)) = connection.take_send_failure() else {
                panic!("expected a nonfatal rejection");
            };
            assert!(
                matches!(*event, CoreEvent::Error { message } if message.starts_with("Paste rejected:") && message.contains(reason))
            );
            assert!(connection.is_connected());
            assert!(!probe.is_stopped());
        }
        assert!(connection.send(paste(2)));
        assert_eq!(probe.drain(), vec![paste(1), paste(5 * mib), paste(2)]);
        assert!(connection.send(paste(64 * mib)));
        assert_eq!(probe.drain().len(), 1);
        drop(probe);
    }

    #[test]
    fn full_batch_channel_rejects_paste_and_releases_its_byte_reservation() {
        let (endpoint, probe) = endpoint();
        let mut connection = EndpointConnection::new(endpoint);
        // Two of these won't coalesce, but 64 fit within the byte budget.
        for _ in 0..64 {
            assert!(connection.send(paste(40 * 1024)));
        }
        assert!(!connection.send(paste(40 * 1024)));
        assert!(matches!(
            connection.take_send_failure(),
            Some(LoopEvent::Core(_))
        ));
        assert_eq!(probe.drain().len(), 64);
        assert!(connection.send(paste(40 * 1024)));
        drop(probe);
    }

    #[test]
    fn send_failure_revokes_input_and_cannot_be_replaced_by_a_clean_worker_exit() {
        let (endpoint, probe) = endpoint();
        let mut connection = EndpointConnection::new(endpoint);
        assert!(!connection.send(CoreCommand::Action {
            boot_id: "a".repeat(1024 * 1024),
            request: Box::new(crate::actions::ActionRequest {
                id: "test".into(),
                action: crate::actions::Action::PaneFocusPrevious(()),
            }),
        }));
        assert!(!connection.is_connected());
        assert!(!connection.send(CoreCommand::Focus { focused: false }));
        let (events, mut receiver) = tokio::sync::mpsc::channel(1);
        probe.finish(&events, Ok(()));
        assert!(receiver.try_recv().is_err());
        let Some(LoopEvent::CoreStopped(Err(error))) = connection.take_send_failure() else {
            panic!("expected a synchronous failure event");
        };
        assert_eq!(error.to_string(), "Core input exceeds 1 MiB");
        assert!(connection.take_send_failure().is_none());
        assert!(probe.drain().is_empty());
    }

    #[test]
    fn detach_waits_for_save_after_already_queued_input() {
        let (handle, probe) = endpoint();
        let mut connection = EndpointConnection::new(handle);
        assert!(connection.send(CoreCommand::Focus { focused: true }));
        let worker = std::thread::spawn(move || {
            probe.acknowledge_detach();
            probe
        });
        drop(connection);
        assert!(worker.join().unwrap().is_stopped());
    }
}
