//! Row retention is a client-local parser policy, not a Core geometry setting.
use super::view::View;
use crate::{config::AdvancedConfig, layout::PaneId};

fn populated(config: &AdvancedConfig, cols: u16) -> View {
    let mut view = View::with_scrollback(cols, 54, 17, config).unwrap();
    let id = PaneId::alloc();
    for row in 0..12_000 {
        // Retention must remain row-based even with styled, wide text.
        view.process_output(
            id,
            format!(
                "\x1b[32m{row:05} 中文 {}\x1b[0m\r\n",
                "x".repeat(cols as usize - 20)
            )
            .as_bytes(),
        );
    }
    view
}

fn history(view: &View) -> usize {
    view.terminal
        .scroll_metrics()
        .unwrap()
        .max_offset_from_bottom
}

#[test]
fn default_scrollback_retains_about_ten_thousand_rows_at_narrow_and_wide_grids() {
    for cols in [80, 195] {
        let view = populated(&AdvancedConfig::default(), cols);
        let kept = history(&view);
        assert!(
            (10_000..=11_000).contains(&kept),
            "cols={cols}, retained={kept}"
        );
        assert!(view
            .terminal
            .recent_text_snapshot(10)
            .text
            .contains("11999 中文"));
    }
}

#[test]
fn configured_scrollback_retains_more_than_the_old_thousand_row_attach_limit() {
    let config = AdvancedConfig {
        scrollback_limit_lines: 5000,
    };
    let view = populated(&config, 195);
    let kept = history(&view);
    assert!((5000..=6000).contains(&kept), "retained={kept}");
    // Copy/search read this same retained parser without scrolling the program.
    assert!(view
        .terminal
        .recent_text_snapshot(4500)
        .text
        .contains("08000 中文"));
}

#[test]
fn copy_mode_keeps_pinned_history_until_exit_then_restores_configured_limit() {
    let config = AdvancedConfig {
        scrollback_limit_lines: 2000,
    };
    let mut view = populated(&config, 100);
    let id = PaneId::alloc();
    view.terminal.scroll_up(60);
    let before = view.terminal.visible_text();
    let kept = history(&view);
    view.set_copy_mode(true, &config).unwrap();
    view.process_output(id, b"stream\r\n".repeat(6000).as_slice());
    assert_eq!(history(&view), kept + 6000);
    assert_eq!(view.terminal.visible_text(), before);
    let revision = view.revision;
    view.set_copy_mode(false, &config).unwrap();
    assert!(view.revision > revision);
    assert_eq!(
        view.terminal.scroll_metrics().unwrap().offset_from_bottom,
        0
    );
    assert!(view.terminal.visible_text().contains("stream"));
    assert!((2000..3000).contains(&history(&view)));
    view.process_output(id, b"more\r\n".repeat(6000).as_slice());
    assert!((2000..3000).contains(&history(&view)));
}

#[test]
fn copy_exit_without_pruning_preserves_content_revision() {
    let config = AdvancedConfig::default();
    let mut view = View::with_scrollback(80, 24, 17, &config).unwrap();
    let revision = view.revision;
    view.set_copy_mode(true, &config).unwrap();
    view.set_copy_mode(false, &config).unwrap();
    assert_eq!(view.revision, revision);
}

#[test]
fn zero_scrollback_rows_disables_history() {
    let config = AdvancedConfig {
        scrollback_limit_lines: 0,
    };
    let mut view = populated(&config, 195);
    assert_eq!(history(&view), 0);
    assert!(view.terminal.visible_text().contains("11999 中文"));
    view.set_copy_mode(true, &config).unwrap();
    view.process_output(
        PaneId::alloc(),
        b"still disabled\r\n".repeat(500).as_slice(),
    );
    assert_eq!(history(&view), 0);
    view.set_copy_mode(false, &config).unwrap();
}
