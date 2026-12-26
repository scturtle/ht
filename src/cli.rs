//! Client configuration commands.
//!
//! The Core-only fork exposes no API-backed CLI: the frozen argument projections
//! that used to build `herdr <group> <command>` were removed with the socket CLI.
use std::time::{SystemTime, UNIX_EPOCH};

pub enum CommandOutcome {
    Handled(i32),
    NotCli,
}

fn run_config_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_config_help();
        return Ok(2);
    };

    match subcommand {
        "check" => config_check(&args[1..]),
        "reset-keys" => config_reset_keys(&args[1..]),
        "help" | "--help" | "-h" => {
            print_config_help();
            Ok(0)
        }
        _ => {
            print_config_help();
            Ok(2)
        }
    }
}

fn config_check(args: &[String]) -> std::io::Result<i32> {
    match args {
        [] => {}
        [flag] if matches!(flag.as_str(), "help" | "--help" | "-h") => {
            eprintln!("usage: ht config check");
            return Ok(0);
        }
        _ => {
            eprintln!("usage: ht config check");
            return Ok(2);
        }
    }

    let diagnostics = crate::config::Config::load().diagnostics;
    if diagnostics.is_empty() {
        println!("config: ok");
    } else {
        println!("config: issues found");
        for diagnostic in &diagnostics {
            println!("{diagnostic}");
        }
    }

    Ok(i32::from(!diagnostics.is_empty()))
}

fn config_reset_keys(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        eprintln!("usage: ht config reset-keys");
        return Ok(2);
    }

    let path = crate::config::config_path();
    if !path.exists() {
        println!(
            "No config file found at {}. Built-in keybindings already apply.",
            path.display()
        );
        return Ok(0);
    }

    let content = std::fs::read_to_string(&path)?;
    let updated = match crate::config::remove_keybinding_config_sections(&content) {
        Ok(Some(updated)) => updated,
        Ok(None) => {
            println!(
                "No [keys] config found in {}. Built-in keybindings already apply.",
                path.display()
            );
            return Ok(0);
        }
        Err(err) => {
            eprintln!(
                "cannot safely reset keys in {}: {err}; leaving config unchanged",
                path.display()
            );
            return Ok(1);
        }
    };

    let backup_path = key_config_backup_path(&path);
    crate::platform::replace_config_with_backup(&path, &backup_path, &content, &updated)?;

    println!("Created backup: {}", backup_path.display());
    println!("Removed [keys] and its subtables from {}.", path.display());
    println!("Built-in keybindings will apply after ht restarts or reloads config.");
    println!(
        "To restore: cp {} {}",
        backup_path.display(),
        path.display()
    );
    Ok(0)
}

pub fn maybe_run(args: &[String]) -> std::io::Result<CommandOutcome> {
    let code = match args.get(1).map(String::as_str) {
        Some("config") => run_config_command(&args[2..])?,
        _ => return Ok(CommandOutcome::NotCli),
    };
    Ok(CommandOutcome::Handled(code))
}

fn key_config_backup_path(path: &std::path::Path) -> std::path::PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.toml");
    path.with_file_name(format!("{file_name}.bak-keybind-v2-{timestamp}"))
}

fn print_config_help() {
    eprintln!("ht config commands:");
    eprintln!("  ht config check  validate config.toml and print diagnostics");
    eprintln!("  ht config reset-keys  back up config.toml and remove custom keybindings");
}
