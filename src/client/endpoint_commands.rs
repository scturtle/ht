//! The single Core command lane, correlated by projection boot and request ID.
use super::{
    connection::EndpointConnection,
    events::{CoreActionError, CoreActionResponse, CoreCommand},
    shell::{EndpointRequest, RequestContext},
};
use crate::actions::ActionRequest;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const ENDPOINT_COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

struct InFlightCommand {
    context: RequestContext,
    sent_at: Instant,
}

#[derive(Default)]
pub(super) struct EndpointCommands {
    queued: VecDeque<Box<EndpointRequest>>,
    in_flight: Option<InFlightCommand>,
}

impl EndpointCommands {
    pub(super) fn enqueue(&mut self, request: Box<EndpointRequest>) {
        self.queued.push_back(request);
    }

    pub(super) fn send_next(&mut self, connection: &mut EndpointConnection) -> Vec<RequestContext> {
        let mut cancelled = Vec::new();
        if self.in_flight.is_some() {
            return cancelled;
        }
        while let Some(request) = self.queued.pop_front() {
            let EndpointRequest { action, context } = *request;
            if !connection.is_connected()
                || !connection.send(CoreCommand::Action {
                    boot_id: context.boot_id.clone(),
                    request: Box::new(ActionRequest {
                        id: context.request_id.clone(),
                        action,
                    }),
                })
            {
                cancelled.push(context);
                continue;
            }
            self.in_flight = Some(InFlightCommand {
                context,
                sent_at: Instant::now(),
            });
            break;
        }
        cancelled
    }

    #[cfg(test)]
    pub(super) fn is_idle(&self) -> bool {
        self.queued.is_empty() && self.in_flight.is_none()
    }

    /// Shell resets its projection on a new boot. Never replay the old requests.
    pub(super) fn observe_snapshot(&mut self, boot: &str) {
        if self
            .in_flight
            .as_ref()
            .is_some_and(|c| c.context.boot_id != boot)
        {
            self.in_flight = None;
        }
        self.queued
            .retain(|request| request.context.boot_id == boot);
    }

    pub(super) fn expire(&mut self, now: Instant) -> Option<(RequestContext, CoreActionError)> {
        let sent_at = self.in_flight.as_ref()?.sent_at;
        if now.saturating_duration_since(sent_at) < ENDPOINT_COMMAND_TIMEOUT {
            return None;
        }
        Some((
            self.in_flight.take()?.context,
            CoreActionError {
                code: Some("endpoint_timeout".into()),
                message:
                    "Core did not respond to the action; delivery is uncertain and was not retried"
                        .into(),
            },
        ))
    }

    pub(super) fn complete(&mut self, response: &CoreActionResponse) -> Option<RequestContext> {
        // A late reply cannot complete a command on a new boot or after a timeout.
        let context = &self.in_flight.as_ref()?.context;
        if context.boot_id != response.boot_id || context.request_id != response.request_id {
            return None;
        }
        Some(self.in_flight.take()?.context)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::ActionResult;
    use crate::client::shell::RequestKind;

    fn reply(boot: &str, id: &str) -> CoreActionResponse {
        CoreActionResponse {
            boot_id: boot.into(),
            request_id: id.into(),
            result: Ok(ActionResult::Ok {}),
        }
    }

    fn in_flight(id: &str) -> InFlightCommand {
        InFlightCommand {
            context: RequestContext {
                boot_id: "boot-a".into(),
                request_id: id.into(),
                method_name: "pane.focus",
                kind: RequestKind::Generic,
            },
            sent_at: Instant::now(),
        }
    }

    #[test]
    fn timeout_does_not_replay_a_command_and_its_late_reply_cannot_complete_the_next_one() {
        let mut commands = EndpointCommands {
            in_flight: Some(in_flight("request-a")),
            ..Default::default()
        };
        let (expired, error) = commands
            .expire(Instant::now() + ENDPOINT_COMMAND_TIMEOUT)
            .unwrap();
        assert_eq!(expired.request_id, "request-a");
        assert_eq!(error.code.as_deref(), Some("endpoint_timeout"));
        assert!(commands.is_idle());
        commands.in_flight = Some(in_flight("next"));
        assert!(commands.complete(&reply("boot-a", "request-a")).is_none());
        assert!(commands.complete(&reply("boot-b", "next")).is_none());
        let response = reply("boot-a", "next");
        assert_eq!(commands.complete(&response).unwrap().request_id, "next");
        assert!(commands.complete(&response).is_none());
        assert!(commands.is_idle());
    }

    #[test]
    fn replacement_boot_retires_uncertain_delivery_without_replaying_it() {
        let mut commands = EndpointCommands {
            in_flight: Some(in_flight("request-a")),
            ..Default::default()
        };
        commands.observe_snapshot("boot-b");
        assert!(commands.is_idle());
        assert!(commands.complete(&reply("boot-a", "request-a")).is_none());
    }
}
