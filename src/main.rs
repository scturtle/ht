use ghostty_vt as ghostty;
use ghostty_vt::pane_graphics_files;
use std::io;
use std::path::PathBuf;
mod actions;
mod build_info;
mod cli;
mod client;
// Historical configuration keys and projections remain parseable even when Core
// does not implement the corresponding feature; no runtime is constructed here.
#[allow(dead_code)]
mod config;
mod copy_mode;
mod input;
mod kitty_graphics;
mod layout;
mod logging;
#[cfg(test)]
mod noninteractive_process;
mod pane;
mod platform;
// Shared semantic messages and presentation data, not a legacy socket codec.
#[allow(dead_code)]
mod protocol;
mod raw_input;
mod render_prof;
mod selection;
mod session;
mod terminal;
mod terminal_effects;
mod ui;

const DEFAULT_CONFIG: &str = r##"# ~/.config/herdr/config.toml — uncomment settings to override defaults.

# Colors follow the terminal unless overridden.
# [theme.custom]
# panel_bg = "reset"
# accent = "#f5c2e7"
# red = "#ff6188"
# green = "#a6e3a1"

[terminal]
# default_shell = ""  # empty: use $SHELL, then /bin/sh

[keys]
# "prefix+n" requires the prefix; "ctrl+alt+n" is a direct shortcut.
# prefix = "ctrl+a"
# help = "prefix+?"
# detach = "prefix+d"
# reload_config = "prefix+shift+r"
# workspace_picker = "prefix+w" # mobile layout only
# goto = "prefix+g" # workspace navigator
# new_workspace = "prefix+shift+n"
# rename_workspace = "prefix+shift+w"
# close_workspace = ""  # unbound; use the workspace context menu
# new_tab = "prefix+c"
# rename_tab = "prefix+shift+t"
# previous_tab = "prefix+p"
# next_tab = "prefix+n"
# move_tab_previous = "ctrl+alt+comma"
# move_tab_next = "ctrl+alt+period"
# switch_tab = "prefix+1..9"
# rename_pane = "prefix+shift+p"
# edit_scrollback = "prefix+e"
# copy_mode = "prefix+["
# last_pane = ""  # e.g. "prefix+tab"
# close_pane = "prefix+x"

[ui]
# mobile_width_threshold = 64  # use mobile layout at or below this width
# redraw_on_focus_gained = true
# mouse_scroll_lines = 3
# tab_bar_position = "bottom"  # top or bottom
# status_indicators = "dots"   # dots or symbols

[ui.toast]
# position = "bottom-center"  # top/bottom + left/center/right
# duration_seconds = 3        # 1..65535
# clipboard_enabled = true    # copy-success notices only

[advanced]
# scrollback_limit_lines = 1000  # rows per pane at startup; 0 disables history
"##;

// Bundled at build time so the printed skill always matches this binary's release.

fn args_as_utf8<I>(args: I) -> Result<Vec<String>, String>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    args.into_iter()
        .enumerate()
        .map(|(index, arg)| {
            arg.into_string()
                .map_err(|_| format!("argument {index} is not valid UTF-8"))
        })
        .collect()
}

const CORE_ONLY_UNAVAILABLE: &str = "the legacy Herdr runtime has been removed; this command/option is unavailable in the Core-only client. Remote Core transport and the CLI API bridge are not implemented. No legacy fallback is used. Manage terminals with hc and select a separate Core home with --core-home <dir>.";
/// Pull `--core-home <path>` out of the argument list.
///
/// Test harnesses and the isolated launcher use it to run against a private
/// Core. It is an argument rather than an environment variable so a client can
/// never be retargeted by something that merely exported a variable.
fn take_core_home(args: &mut Vec<String>) -> io::Result<Option<PathBuf>> {
    let Some(index) = args.iter().position(|arg| arg == "--core-home") else {
        return Ok(None);
    };
    let path = args
        .get(index + 1)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "--core-home needs a directory argument",
            )
        })?
        .clone();
    args.drain(index..=index + 1);
    let path = PathBuf::from(path);
    Ok(Some(if path.is_absolute() {
        path
    } else {
        std::env::current_dir()?.join(path)
    }))
}

/// Select which `hc` session socket this client drives.
///
/// An isolated test uses a named session so it never touches the one a person
/// is working in. The name is restricted to a safe alphabet because it is
/// interpolated into a socket path.
fn take_core_session(args: &mut Vec<String>) -> io::Result<Option<String>> {
    let Some(index) = args.iter().position(|arg| arg == "--core-session") else {
        return Ok(None);
    };
    let name = args
        .get(index + 1)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "--core-session needs a name argument",
            )
        })?
        .clone();
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "--core-session accepts letters, digits, '-' and '_' only",
        ));
    }
    args.drain(index..=index + 1);
    Ok(Some(name))
}

fn main() -> io::Result<()> {
    let args = args_as_utf8(std::env::args_os())
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
    let mut args = args;
    if let Some(home) = take_core_home(&mut args)? {
        session::set_data_dir(home);
    }
    if let Some(session_name) = take_core_session(&mut args)? {
        session::set_core_session(session_name);
    }
    let args = args;
    let tail = &args[1..];
    match tail {
        [] => {}
        [flag] if flag == "--core" => {}
        [flag] if flag == "--help" || flag == "-h" || flag == "help" => {
            println!("ht — existing TUI, powered exclusively by herdr-core\n\nUsage: ht [--core] [--core-home <dir>] [--core-session <name>]\n       ht --version | --default-config\n       ht config check | config reset-keys\n\nCore executable: HERDR_CORE_BIN (default: herdr-core)\nCore home (client state): --core-home <dir>\nCore session: --core-session <name> (default: default, the session hc uses)\nThe default Core starts if needed. HC_SOCKET attaches only (cannot combine with --core-session).\nLayout: herdr-app\nState source: OSC 7501 only; unreported programs have no agent state.\n\nLegacy server, --remote, --machine, --session, direct attach, integration installers, and socket CLI commands are unavailable. There is no old-runtime fallback.");
            return Ok(());
        }
        [flag] if flag == "--version" || flag == "-V" => {
            println!("herdr {} (Core-only)", build_info::version());
            return Ok(());
        }
        [flag] if flag == "--default-config" => {
            print!("{DEFAULT_CONFIG}");
            return Ok(());
        }
        [group, ..] if group == "config" => {
            let outcome = cli::maybe_run(&args)?;
            if let cli::CommandOutcome::Handled(code) = outcome {
                std::process::exit(code)
            }
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "unsupported client command",
            ));
        }
        // Updating this personal fork with upstream binaries would restore the
        // retired runtime, so `update` is not a known command.
        _ => {
            eprintln!("herdr: {CORE_ONLY_UNAVAILABLE}");
            std::process::exit(2)
        }
    }
    // Loading here surfaces configuration diagnostics before the client starts;
    // the client re-reads the live configuration itself.
    let _ = config::Config::load();
    client::run_core_client()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_only_advertises_the_single_override_layer() {
        let config: config::Config = toml::from_str(DEFAULT_CONFIG).unwrap();
        assert!(config.theme.custom.is_none());
        assert!(DEFAULT_CONFIG.contains("# [theme.custom]"));
        for retired in [
            "auto_switch",
            "dark_name",
            "light_name",
            "ui.sound",
            "ui.toast.herdr",
            "open_notification_target",
            "# settings =",
            "theme.custom.light",
            "theme.custom.dark",
            "mouse_capture",
            "copy_on_select",
            "host_cursor",
            "confirm_close",
            "prompt_new_tab_name",
            "prompt_new_workspace_name",
            "pane_borders",
            "pane_outer_borders",
            "pane_scrollbars",
            "pane_gaps",
            "show_agent_labels_on_pane_borders",
            "hide_tab_bar_when_single_tab",
            "window_title",
            "tab_bar_right",
            "tab_bar_right_separator",
            "agent_panel_scope",
            "agent_panel_sort",
            "scrollback_limit_bytes",
            "scrollback_lines",
        ] {
            assert!(!DEFAULT_CONFIG.contains(retired), "{retired}");
        }
    }

    fn invalid_utf8_arg() -> std::ffi::OsString {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(vec![0xff])
    }

    #[test]
    fn core_home_flag_is_taken_out_of_the_argument_list() {
        let mut args = vec![
            "herdr".to_owned(),
            "--core-home".to_owned(),
            "/x".to_owned(),
        ];
        assert_eq!(
            take_core_home(&mut args).unwrap(),
            Some(PathBuf::from("/x"))
        );
        assert_eq!(args, vec!["herdr".to_owned()]);
    }

    #[test]
    fn core_home_flag_makes_a_relative_path_absolute() {
        let mut args = vec![
            "herdr".to_owned(),
            "--core-home".to_owned(),
            "rel".to_owned(),
        ];
        let home = take_core_home(&mut args).unwrap().unwrap();
        assert!(home.is_absolute(), "{home:?} must be resolved");
        assert!(home.ends_with("rel"));
    }

    #[test]
    fn core_home_flag_requires_a_directory() {
        let mut args = vec!["herdr".to_owned(), "--core-home".to_owned()];
        let error = take_core_home(&mut args).expect_err("a missing value must be refused");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn args_as_utf8_reports_the_offending_argument_instead_of_panicking() {
        let args = vec![
            std::ffi::OsString::from("herdr"),
            std::ffi::OsString::from("pane"),
            invalid_utf8_arg(),
        ];
        assert_eq!(
            args_as_utf8(args).unwrap_err(),
            "argument 2 is not valid UTF-8"
        );
    }
}
