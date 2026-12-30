//! Terminal setup and restoration for the rendered client.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crossterm::cursor::{SetCursorStyle, Show};
use crossterm::event::{
    DisableBracketedPaste, DisableFocusChange, EnableBracketedPaste, EnableFocusChange,
};
use crossterm::execute;
use crossterm::terminal::{DisableLineWrap, EnableLineWrap, LeaveAlternateScreen};

use super::modes::{
    clear_host_mouse_reporting, pop_keyboard_enhancement_flags, push_keyboard_enhancement_flags,
    set_mouse_capture_with, write_host_keyboard_protocol_refresh,
};
use super::probe::{query_host_capabilities, sync_host_input, HostTerminalProbe};
use crate::client::frame_output::clear_received_kitty_graphics;

// ---------------------------------------------------------------------------
// Terminal setup / restore
// ---------------------------------------------------------------------------

/// Sets up the terminal for client mode (raw mode, mouse capture, keyboard enhancements).
///
/// Returns a guard that restores the terminal when dropped.
pub(in crate::client) fn setup_terminal() -> io::Result<TerminalGuard> {
    ratatui::init();
    setup_terminal_with(
        TerminalGuard::new(),
        &mut io::stdout(),
        query_host_capabilities,
    )
}

/// Adapter setup after Ratatui initialization. Inject I/O and queries so failures
/// can exercise the real progress flags and Drop without touching a live terminal.
pub(super) fn setup_terminal_with(
    mut terminal_guard: TerminalGuard,
    writer: &mut impl io::Write,
    probe: impl FnOnce() -> (HostTerminalProbe, Vec<u8>),
) -> io::Result<TerminalGuard> {
    clear_host_mouse_reporting(writer)?;
    terminal_guard.reset_keyboard_enhancements = true;
    push_keyboard_enhancement_flags(writer)?;
    let (host_probe, buffered_host_input) = probe();
    set_mouse_capture_with(writer, true, false)?;
    execute!(&mut *writer, EnableBracketedPaste, EnableFocusChange)?;
    execute!(writer, DisableLineWrap)?;

    terminal_guard.host_probe = host_probe;
    terminal_guard.buffered_host_input = buffered_host_input;
    Ok(terminal_guard)
}

/// Guard that restores the terminal when dropped.
pub(in crate::client) struct TerminalGuard {
    pub(in crate::client) host_probe: HostTerminalProbe,
    /// Only explicit detach can request a round trip, after the reader joins.
    pub(in crate::client) sync_input_on_restore: bool,
    buffered_host_input: Vec<u8>,
    reset_keyboard_enhancements: bool,
    // Shared attempt claim, not a success flag: failed I/O must not trigger another pop.
    restore_claimed: Arc<AtomicBool>,
    #[cfg(test)]
    test_restore: Option<Arc<TestRestore>>,
}

pub(super) fn write_terminal_restore_postlude(writer: &mut impl io::Write) -> io::Result<()> {
    // Restore a visible cursor and reset DECSCUSR back to the terminal default.
    execute!(writer, Show, SetCursorStyle::DefaultUserShape)
}

fn restore_terminal_state_once(
    restore_claimed: &AtomicBool,
    reset_keyboard_enhancements: bool,
    sync_input: bool,
    #[cfg(test)] test_restore: Option<&TestRestore>,
) -> io::Result<()> {
    // Claim before any I/O. An error (or panic) must never cause a second stack pop.
    if restore_claimed.swap(true, Ordering::AcqRel) {
        return Ok(());
    }
    #[cfg(test)]
    if let Some(restore) = test_restore {
        return restore(reset_keyboard_enhancements);
    }
    restore_terminal_state_with(
        &mut io::stdout(),
        reset_keyboard_enhancements,
        |writer| clear_received_kitty_graphics(writer),
        || {
            // Reporting is off, but the tty is still raw and stdin is ours.
            if sync_input {
                sync_host_input();
            }
            ratatui::try_restore()
        },
    )
}

/// Stop input reporting before restoring the tty and cursor.
/// Raw restore errors take priority over cursor errors.
pub(super) fn restore_terminal_state_with<W: io::Write>(
    writer: &mut W,
    reset_keyboard_enhancements: bool,
    clear_graphics: impl FnOnce(&mut W) -> io::Result<()>,
    restore_terminal: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let _ = clear_graphics(writer);

    if reset_keyboard_enhancements {
        let _ = pop_keyboard_enhancement_flags(writer);
    }

    let _ = execute!(
        &mut *writer,
        EnableLineWrap,
        DisableFocusChange,
        DisableBracketedPaste
    );
    let _ = set_mouse_capture_with(writer, false, false);
    // Leave the alternate screen before returning the tty so Kitty also
    // stops translating wheel events to arrow keys.
    let _ = execute!(&mut *writer, LeaveAlternateScreen);

    let restore_result = restore_terminal();
    let cursor_result = write_terminal_restore_postlude(writer);
    restore_result.and(cursor_result)
}

impl TerminalGuard {
    fn new() -> Self {
        Self {
            host_probe: HostTerminalProbe::default(),
            sync_input_on_restore: false,
            buffered_host_input: Vec::new(),
            reset_keyboard_enhancements: false,
            restore_claimed: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            test_restore: None,
        }
    }

    fn restore_state(&self) -> io::Result<()> {
        restore_terminal_state_once(
            &self.restore_claimed,
            self.reset_keyboard_enhancements,
            self.sync_input_on_restore,
            #[cfg(test)]
            self.test_restore.as_deref(),
        )
    }

    pub(in crate::client) fn take_buffered_host_input(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.buffered_host_input)
    }

    /// Re-sends the keyboard and input modes enabled at setup. A host that
    /// reset its terminal state (a reconnect or window reload) forgets them,
    /// which turns Shift+Enter and Ctrl+Enter into plain Enter.
    pub(in crate::client) fn refresh_host_keyboard_protocol(
        &self,
        writer: &mut impl io::Write,
        focus_reporting: bool,
    ) -> io::Result<()> {
        // Direct attach leaves these modes to the attached pane.
        if !self.reset_keyboard_enhancements || self.restore_claimed.load(Ordering::Acquire) {
            return Ok(());
        }
        write_host_keyboard_protocol_refresh(writer, focus_reporting)
    }

    /// Captures the restoration state for use by the process panic hook.
    pub(in crate::client) fn panic_restore(&self) -> impl Fn() + Send + Sync + 'static {
        let restore_claimed = self.restore_claimed.clone();
        let reset_keyboard_enhancements = self.reset_keyboard_enhancements;
        #[cfg(test)]
        let test_restore = self.test_restore.clone();
        move || {
            let _ = restore_terminal_state_once(
                &restore_claimed,
                reset_keyboard_enhancements,
                false,
                #[cfg(test)]
                test_restore.as_deref(),
            );
        }
    }

    pub(in crate::client) fn restore(self) -> io::Result<()> {
        self.restore_state()
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let _ = self.restore_state();
    }
}

// Per-guard test I/O only: no process-wide panic hook, stdout or raw-mode mutation.
#[cfg(test)]
type TestRestore = dyn Fn(bool) -> io::Result<()> + Send + Sync;

#[cfg(test)]
pub(super) fn terminal_guard_for_test(
    restore: impl Fn(bool) -> io::Result<()> + Send + Sync + 'static,
) -> TerminalGuard {
    let mut guard = TerminalGuard::new();
    guard.test_restore = Some(Arc::new(restore));
    guard
}

#[cfg(test)]
pub(super) fn refresh_test_guard(client_protocols: bool) -> TerminalGuard {
    let mut guard = terminal_guard_for_test(|_| Ok(()));
    guard.reset_keyboard_enhancements = client_protocols;
    guard
}

#[cfg(test)]
impl TerminalGuard {
    pub(super) fn mark_restore_claimed_for_test(&self) {
        self.restore_claimed.store(true, Ordering::Release);
    }
}
