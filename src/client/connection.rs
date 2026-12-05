//! The UI's endpoint lifecycle. Core relay I/O and recovery live in `client::core`.
use super::{
    core::EndpointHandle,
    events::{ClientLoopEvent, CoreCommand},
};
use std::{
    io,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ClientEndpointStatus {
    /// No projection has arrived yet.
    Connecting,
    Online,
    #[cfg(test)]
    Reconnecting,
}

/// Owns the UI endpoint and revokes it on a send failure.
pub(crate) struct EndpointConnection {
    endpoint: Option<EndpointHandle>,
    send_failure: Option<io::Error>,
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
            Err(error) => {
                self.endpoint = None;
                self.send_failure = Some(error);
                false
            }
        }
    }
    /// Handle a synchronous failure before waiting for more events. The UI
    /// cannot send into its own bounded event queue without risking deadlock.
    pub(super) fn take_send_failure(&mut self) -> Option<ClientLoopEvent> {
        self.send_failure
            .take()
            .map(|error| ClientLoopEvent::CoreStopped(Err(error)))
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
            Ok(ClientLoopEvent::CoreStopped(Ok(())))
        ));
    }

    #[test]
    fn worker_failure_follows_its_final_output_and_keeps_the_original_error() {
        let (endpoint, probe) = endpoint();
        let (events, mut receiver) = tokio::sync::mpsc::channel(3);
        events
            .try_send(ClientLoopEvent::Core(Box::new(CoreEvent::TerminalBell {
                count: 1,
            })))
            .unwrap();
        probe.finish(
            &events,
            Err(io::Error::new(io::ErrorKind::TimedOut, "writer deadline")),
        );
        probe.finish(&events, Ok(()));
        assert!(matches!(receiver.try_recv(), Ok(ClientLoopEvent::Core(_))));
        let mut connection = EndpointConnection::new(endpoint);
        assert!(!connection.send(CoreCommand::Focus { focused: false }));
        assert!(connection.take_send_failure().is_none());
        let Ok(ClientLoopEvent::CoreStopped(Err(error))) = receiver.try_recv() else {
            panic!("expected the worker's original failure event");
        };
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert_eq!(error.to_string(), "writer deadline");
        assert!(receiver.try_recv().is_err());
        assert!(probe.drain().is_empty());
    }

    #[test]
    fn send_failure_revokes_input_and_cannot_be_replaced_by_a_clean_worker_exit() {
        let (endpoint, probe) = endpoint();
        let mut connection = EndpointConnection::new(endpoint);
        assert!(!connection.send(CoreCommand::PaneInput {
            pane_id: "terminal".into(),
            events: vec![crate::protocol::ClientPaneInputEvent::Paste(
                "a".repeat(1024 * 1024)
            )],
        }));
        assert!(!connection.is_connected());
        assert!(!connection.send(CoreCommand::Focus { focused: false }));
        let (events, mut receiver) = tokio::sync::mpsc::channel(1);
        probe.finish(&events, Ok(()));
        assert!(receiver.try_recv().is_err());
        let Some(ClientLoopEvent::CoreStopped(Err(error))) = connection.take_send_failure() else {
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
