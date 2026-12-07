use super::*;
use std::time::Instant;

pub(super) fn dispatch_client_shell_actions(
    actions: Vec<shell::ClientShellAction>,
    commands: &mut endpoint_commands::EndpointCommands,
    endpoints: &mut connection::EndpointConnection,
    shell: &mut shell::ClientShellState,
    children: &mut Vec<std::process::Child>,
) -> bool {
    let mut repaint = false;
    for action in actions {
        match action {
            shell::ClientShellAction::Endpoint { boot_id, request } => {
                if endpoints.is_connected() {
                    commands.enqueue(boot_id, request);
                } else {
                    repaint |= shell.cancel_endpoint_request(&request.id);
                }
            }
            shell::ClientShellAction::ClipboardWrite(bytes) => {
                if crate::selection::write_osc52_bytes(&bytes) {
                    repaint |= shell.show_copy_feedback(Instant::now());
                }
            }
            shell::ClientShellAction::OpenSafeWebUrl(url) => {
                if crate::client::shell::safe_web_url(&url).is_some() {
                    match crate::platform::open_url(&url) {
                        Ok(Some(child)) => children.push(child),
                        Ok(None) => {}
                        Err(error) => warn!(%error,%url,"failed to open pane URL"),
                    }
                }
            }
            shell::ClientShellAction::Keybind(action) => debug!(
                ?action,
                "client shell action awaits its presentation family"
            ),
        }
    }
    for id in commands.send_next(endpoints) {
        repaint |= shell.cancel_endpoint_request(&id);
    }
    repaint
}

pub(super) fn client_shell_resize_message(
    shell: &shell::ClientShellState,
    cols: u16,
    rows: u16,
    cell_width_px: u32,
    cell_height_px: u32,
) -> CoreCommand {
    CoreCommand::Resize {
        cell_width_px,
        cell_height_px,
        surface_size: shell.surface_size(cols, rows),
    }
}
pub(super) fn sync_client_shell_keyboard_report_all(
    state: &mut ClientState,
) -> Result<(), ClientError> {
    let desired =
        state.pane_keyboard_report_all || state.shell.host_keyboard_report_all_requested();
    if desired != state.keyboard_report_all_active {
        host_terminal::set_host_kitty_keyboard_report_all(&mut io::stdout(), desired)
            .map_err(ClientError::ConnectionFailed)?;
        state.keyboard_report_all_active = desired;
        state.shell.set_host_reports_all_keys(desired);
    }
    Ok(())
}
pub(super) fn install_client_shell_snapshot(
    state: &mut ClientState,
    snapshot: Box<crate::protocol::ClientShellSnapshot>,
) {
    let shell = &mut state.shell;
    let epoch_changed = shell.set_snapshot(snapshot);
    let cleanup = shell.take_pending_graphics_cleanup();
    let frame = shell.compose(state.reported_size.0, state.reported_size.1);
    if epoch_changed {
        state.request_repaint();
    }
    state.present_graphics(&cleanup);
    if let Some(frame) = frame {
        state.present_frame(frame);
    }
}
pub(super) fn finish_client_shell_input(
    state: &mut ClientState,
    outcome: shell::ClientShellInput,
    endpoints: &mut connection::EndpointConnection,
    commands: &mut endpoint_commands::EndpointCommands,
) -> Result<bool, ClientError> {
    if outcome.detach {
        return Ok(true);
    }
    if outcome.resize {
        let resize = client_shell_resize_message(
            &state.shell,
            state.reported_size.0,
            state.reported_size.1,
            state.reported_cell_size.0,
            state.reported_cell_size.1,
        );
        endpoints.send(resize);
    }
    if outcome.refresh_host_colors {
        query_host_terminal_theme(&state.host_color_replies_expected);
    }
    sync_client_shell_keyboard_report_all(state)?;
    let dispatch_repaint = dispatch_client_shell_actions(
        outcome.actions,
        commands,
        endpoints,
        &mut state.shell,
        &mut state.detached_process_children,
    );
    let ready = state.shell.has_snapshot();
    for request in outcome.requests {
        // Host observations are meaningful before the first snapshot or paint.
        if matches!(&request, CoreCommand::HostTheme { .. }) || ready {
            endpoints.send(request);
        }
    }
    if outcome.repaint || dispatch_repaint {
        if let Some(frame) = state
            .shell
            .compose(state.reported_size.0, state.reported_size.1)
        {
            state.present_frame(frame);
        }
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_repaint_is_presented_only_when_requested_and_still_attached() {
        let (handle, _probe) = super::super::core::test_support::endpoint();
        let mut connection = connection::EndpointConnection::new(handle);
        let mut commands = endpoint_commands::EndpointCommands::default();
        let mut state = ClientState::test_new();
        for (detach, repaint, should_present) in [
            (false, false, false),
            (false, true, true),
            (true, true, false),
        ] {
            state.request_repaint(); // Cleared only when a frame is presented successfully.
            let outcome = shell::ClientShellInput {
                detach,
                repaint,
                ..Default::default()
            };
            assert_eq!(
                finish_client_shell_input(&mut state, outcome, &mut connection, &mut commands)
                    .unwrap(),
                detach
            );
            assert_eq!(!state.repaint_pending, should_present);
        }
    }

    #[test]
    fn failed_ui_send_produces_one_stop_event_without_retrying() {
        let (handle, probe) = super::super::core::test_support::endpoint();
        drop(probe);
        let mut connection = connection::EndpointConnection::new(handle);
        let mut state = ClientState::test_new();
        let outcome = state.shell.handle_raw_events(vec![
            crate::raw_input::RawInputEvent::HostDefaultColor {
                kind: crate::terminal::DefaultColorKind::Background,
                color: crate::terminal::RgbColor { r: 1, g: 2, b: 3 },
            },
            crate::raw_input::RawInputEvent::HostDefaultColor {
                kind: crate::terminal::DefaultColorKind::Foreground,
                color: crate::terminal::RgbColor { r: 4, g: 5, b: 6 },
            },
        ]);
        assert!(outcome.requests.len() >= 2);
        assert!(
            matches!(
                finish_client_shell_input(
                    &mut state,
                    outcome,
                    &mut connection,
                    &mut endpoint_commands::EndpointCommands::default(),
                ),
                Ok(false)
            ),
            "a send failure must follow the normal lifecycle transition"
        );
        assert!(!connection.is_connected());
        let Some(ClientLoopEvent::CoreStopped(Err(error))) = connection.take_send_failure() else {
            panic!("expected a send failure");
        };
        assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
        assert!(connection.take_send_failure().is_none());
    }

    #[test]
    fn host_color_reaches_server_before_first_snapshot() {
        let (handle, probe) = super::super::core::test_support::endpoint();
        let mut endpoints = connection::EndpointConnection::new(handle);
        let mut state = ClientState::test_new();
        assert!(!state.shell.has_snapshot());
        let outcome = state.shell.handle_raw_events(vec![
            crate::raw_input::RawInputEvent::HostDefaultColor {
                kind: crate::terminal::DefaultColorKind::Background,
                color: crate::terminal::RgbColor {
                    r: 0x11,
                    g: 0x22,
                    b: 0x33,
                },
            },
        ]);
        let mut endpoint_commands = endpoint_commands::EndpointCommands::default();
        finish_client_shell_input(&mut state, outcome, &mut endpoints, &mut endpoint_commands)
            .unwrap();

        assert_eq!(
            probe.drain(),
            vec![CoreCommand::HostTheme {
                update: crate::protocol::ClientHostThemeUpdate::DefaultColor {
                    kind: crate::protocol::ClientHostDefaultColorKind::Background,
                    color: crate::protocol::ClientHostColor {
                        r: 0x11,
                        g: 0x22,
                        b: 0x33,
                    },
                },
            }]
        );

        let outcome = state.shell.handle_raw_events(vec![
            crate::raw_input::RawInputEvent::HostDefaultColor {
                kind: crate::terminal::DefaultColorKind::Foreground,
                color: crate::terminal::RgbColor { r: 4, g: 5, b: 6 },
            },
        ]);
        finish_client_shell_input(&mut state, outcome, &mut endpoints, &mut endpoint_commands)
            .unwrap();
        assert_eq!(
            probe.drain().len(),
            1,
            "the next theme update is forwarded without waiting for a paint"
        );
        drop(probe);
    }
}
