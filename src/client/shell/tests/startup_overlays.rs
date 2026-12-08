use super::*;

#[test]
fn startup_config_diagnostics_are_client_rendered_and_survive_core_reconnect() {
    let config = ClientShellConfig::from_config(&Config::default())
        .with_startup_config_diagnostic(Some("local config warning".into()));
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    let frame = state.compose(106, 20).expect("diagnostic frame");
    assert!(frame_rows(&frame)
        .iter()
        .any(|row| row.contains("local config warning")));

    state.handle_input_bytes(b"x");
    let mut reconnected = snapshot();
    reconnected.boot_id = "new-boot".into();
    state.set_snapshot(Box::new(reconnected));
    assert_eq!(
        state.config_diagnostic.as_deref(),
        Some("local config warning")
    );
}

#[test]
fn config_diagnostic_offsets_the_endpoint_notice() {
    let mut state = state_with_snapshot(snapshot());
    state.config.toast.position = crate::config::ToastPosition::TopRight;
    state.set_pane_surface(surface());
    assert!(state.receive_endpoint_error("Input rejected".into()));

    for diagnostic in ["one-line warning", "first warning\nsecond warning"] {
        state.config_diagnostic = Some(diagnostic.into());
        state.compose(106, 20).expect("diagnostic and notice");
        assert_eq!(state.hits.notification_toast.y, 1);
    }
}

#[test]
fn local_reload_keeps_key_diagnostics_and_ignores_retired_commands() {
    let initial: Config = toml::from_str(
        "[keys]\nprefix = 'ctrl+a'\n[[keys.command]]\nkey = 'f8'\ncommand = 'local-only'",
    )
    .unwrap();
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&initial));
    let mut projection = snapshot();
    state.set_snapshot(Box::new(projection.clone()));
    assert_eq!(state.config.keybinds.prefix, initial.prefix_keys());
    assert!(state.visible_notice.is_none());

    // Routine projection updates cannot replace the local keymap or reset an active prefix.
    state.mode = ClientShellMode::Prefix;
    projection.revision += 1;
    state.set_snapshot(Box::new(projection));
    assert_eq!(state.mode, ClientShellMode::Prefix);
    assert_eq!(state.config.keybinds.prefix, initial.prefix_keys());

    let _guard = crate::config::test_config_env_lock().lock().unwrap();
    let path = std::env::temp_dir().join(format!(
        "ht-local-keymap-reload-{}-{}.toml",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let content = "[keys]\nprefix = 'ctrl+x'\nclose_pane = 'x'\n\
                   [[keys.command]]\nkey = 'f8'\ncommand = 'still-local-only'\n";
    std::fs::write(&path, content).unwrap();
    let previous = std::env::var_os(crate::config::CONFIG_PATH_ENV_VAR);
    std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path);
    // Exercise the actual shell reload method, not just the config parser.
    state.reload_client_config();
    match previous {
        Some(value) => std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, value),
        None => std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR),
    }
    let unchanged = std::fs::read_to_string(&path).unwrap();
    std::fs::remove_file(path).unwrap();

    assert_eq!(unchanged, content);
    assert_eq!(
        state.config.keybinds.prefix,
        vec![(KeyCode::Char('x'), KeyModifiers::CONTROL)]
    );
    assert!(state
        .config
        .keybinds
        .keybinds
        .close_pane
        .bindings
        .is_empty());
    assert!(
        state.config_diagnostic.is_some(),
        "local key diagnostics must stay visible"
    );
    assert!(keybindings::resolve_direct_binding(
        &state.config.keybinds.keybinds,
        &crate::input::TerminalKey::new(KeyCode::F(8), KeyModifiers::empty()),
    )
    .is_none());
    assert!(state.visible_notice.is_none());
}
