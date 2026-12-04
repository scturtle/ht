//! The single Core command lane, correlated by projection boot and request ID.
use super::{
    connection::EndpointConnection,
    events::{CoreActionError, CoreActionResponse, CoreCommand},
};
use crate::actions::ActionRequest;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
const ENDPOINT_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
struct QueuedCommand {
    boot_id: String,
    request: Box<ActionRequest>,
}
struct InFlightCommand {
    boot_id: String,
    request_id: String,
    sent_at: Instant,
}
#[derive(Default)]
pub(super) struct EndpointCommands {
    queued: VecDeque<QueuedCommand>,
    in_flight: Option<InFlightCommand>,
}
impl EndpointCommands {
    pub(super) fn enqueue(&mut self, boot_id: String, request: Box<ActionRequest>) {
        self.queued.push_back(QueuedCommand { boot_id, request });
    }
    pub(super) fn send_next(&mut self, connection: &mut EndpointConnection) -> Vec<String> {
        let mut cancelled = Vec::new();
        if self.in_flight.is_some() {
            return cancelled;
        }
        while let Some(command) = self.queued.pop_front() {
            let request_id = command.request.id.clone();
            if !connection.is_connected() {
                cancelled.push(request_id);
                continue;
            }
            let message = CoreCommand::Action {
                boot_id: command.boot_id.clone(),
                request: command.request,
            };
            if !connection.send(message) {
                cancelled.push(request_id);
                continue;
            }
            self.in_flight = Some(InFlightCommand {
                boot_id: command.boot_id,
                request_id,
                sent_at: Instant::now(),
            });
            break;
        }
        cancelled
    }
    fn matches(&self, boot: &str, id: &str) -> bool {
        self.in_flight
            .as_ref()
            .is_some_and(|c| c.boot_id == boot && c.request_id == id)
    }
    #[cfg(test)]
    pub(super) fn accepts_response(&self, boot: &str, id: &str) -> bool {
        self.matches(boot, id)
    }
    #[cfg(test)]
    pub(super) fn is_idle(&self) -> bool {
        self.queued.is_empty() && self.in_flight.is_none()
    }
    /// A replacement Core cannot inherit actions issued to an older boot.
    /// Retire uncertain in-flight delivery; never replay the old request.
    pub(super) fn observe_snapshot(&mut self, boot: &str) -> Vec<String> {
        let mut cancelled = Vec::new();
        if self.in_flight.as_ref().is_some_and(|c| c.boot_id != boot) {
            if let Some(c) = self.in_flight.take() {
                cancelled.push(c.request_id);
            }
        }
        self.queued.retain(|c| {
            if c.boot_id == boot {
                true
            } else {
                cancelled.push(c.request.id.clone());
                false
            }
        });
        cancelled
    }
    pub(super) fn expire(&mut self, now: Instant) -> Option<CoreActionResponse> {
        let sent_at = self.in_flight.as_ref()?.sent_at;
        if now.saturating_duration_since(sent_at) < ENDPOINT_COMMAND_TIMEOUT {
            return None;
        }
        let command = self.in_flight.take()?;
        Some(CoreActionResponse {
            boot_id: command.boot_id,
            request_id: command.request_id,
            result: Err(CoreActionError {
                code: Some("endpoint_timeout".into()),
                message:
                    "Core did not respond to the action; delivery is uncertain and was not retried"
                        .into(),
            }),
        })
    }
    pub(super) fn complete(&mut self, response: &CoreActionResponse) -> bool {
        // A late reply cannot complete a command on a new boot or after a timeout.
        if !self.matches(&response.boot_id, &response.request_id) {
            return false;
        }
        self.in_flight = None;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::ActionResult;

    fn reply(boot: &str, id: &str) -> CoreActionResponse {
        CoreActionResponse {
            boot_id: boot.into(),
            request_id: id.into(),
            result: Ok(ActionResult::Ok {}),
        }
    }

    fn commands() -> EndpointCommands {
        EndpointCommands {
            in_flight: Some(InFlightCommand {
                boot_id: "boot-a".into(),
                request_id: "request-a".into(),
                sent_at: Instant::now(),
            }),
            ..Default::default()
        }
    }
    #[test]
    fn response_completion_is_correlated_and_clears_the_lane() {
        let mut c = commands();
        for (boot, id) in [("boot-b", "request-a"), ("boot-a", "request-b")] {
            assert!(!c.complete(&reply(boot, id)));
            assert!(c.in_flight.is_some());
        }
        assert!(c.complete(&reply("boot-a", "request-a")));
        assert!(c.in_flight.is_none());
    }
    #[test]
    fn timeout_does_not_replay_a_command_and_its_late_reply_cannot_complete_the_next_one() {
        let mut c = commands();
        let expired = c.expire(Instant::now() + ENDPOINT_COMMAND_TIMEOUT).unwrap();
        assert_eq!(expired.request_id, "request-a");
        assert_eq!(
            expired.result.unwrap_err().code.as_deref(),
            Some("endpoint_timeout")
        );
        assert!(c.is_idle());
        assert!(c
            .expire(Instant::now() + ENDPOINT_COMMAND_TIMEOUT)
            .is_none());
        c.in_flight = Some(InFlightCommand {
            boot_id: "boot-a".into(),
            request_id: "next".into(),
            sent_at: Instant::now(),
        });
        assert!(!c.complete(&reply("boot-a", "request-a")));
        assert!(c.accepts_response("boot-a", "next"));
    }
    #[test]
    fn replacement_boot_retires_uncertain_delivery_without_replaying_it() {
        let mut c = commands();
        assert_eq!(c.observe_snapshot("boot-b"), ["request-a"]);
        assert!(c.in_flight.is_none() && c.queued.is_empty());
        assert!(c.observe_snapshot("boot-b").is_empty());
        assert!(!c.complete(&reply("boot-a", "request-a")));
    }
}
