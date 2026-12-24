//! Host mouse and keyboard mode sequences; no pane terminal state lives here.

use std::io::{self, Write};

use crossterm::event::{
    DisableMouseCapture, EnableBracketedPaste, EnableFocusChange, EnableMouseCapture,
    KeyboardEnhancementFlags, PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::{execute, queue};

fn host_keyboard_enhancement_flags() -> KeyboardEnhancementFlags {
    KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
        | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        | KeyboardEnhancementFlags::REPORT_ALTERNATE_KEYS
        | KeyboardEnhancementFlags::REPORT_ALL_KEYS_AS_ESCAPE_CODES
        // Kitty flag 16 (report associated text) is unnamed in crossterm.
        | KeyboardEnhancementFlags::from_bits_retain(16)
}

// Stop event generation before changing encodings. Resetting SGR first can
// turn an in-flight wheel/motion event into a legacy X10 report during cleanup.
const DISABLE_HOST_MOUSE_REPORTING_SEQUENCE: &[u8] =
    b"\x1b[?1003l\x1b[?1002l\x1b[?1000l\x1b[?9l\x1b[?1006l\x1b[?1016l\x1b[?1015l\x1b[?1005l";

pub(in crate::client) fn clear_host_mouse_reporting<W: Write>(writer: &mut W) -> io::Result<()> {
    writer.write_all(DISABLE_HOST_MOUSE_REPORTING_SEQUENCE)?;
    writer.flush()
}

pub(in crate::client) fn effective_mouse_capture(
    server_enabled: bool,
    local_preference: bool,
) -> bool {
    server_enabled || local_preference
}

pub(in crate::client) fn effective_sgr_pixel_mouse(
    enabled: bool,
    requested: bool,
    pixel_mouse_available: bool,
) -> bool {
    enabled && requested && pixel_mouse_available
}

pub(in crate::client) fn set_mouse_capture(enabled: bool, sgr_pixels: bool) -> io::Result<()> {
    set_mouse_capture_with(&mut io::stdout(), enabled, sgr_pixels)
}

pub(super) fn set_mouse_capture_with(
    writer: &mut impl Write,
    enabled: bool,
    sgr_pixels: bool,
) -> io::Result<()> {
    clear_host_mouse_reporting(writer)?;
    if enabled {
        execute!(&mut *writer, EnableMouseCapture)?;
        if sgr_pixels {
            writer.write_all(b"\x1b[?1016h")?;
            writer.flush()?;
        }
        Ok(())
    } else {
        execute!(&mut *writer, DisableMouseCapture)
    }
}

pub(super) fn push_keyboard_enhancement_flags(writer: &mut impl Write) -> io::Result<()> {
    execute!(
        writer,
        PushKeyboardEnhancementFlags(host_keyboard_enhancement_flags())
    )
}

pub(super) fn pop_keyboard_enhancement_flags(writer: &mut impl Write) -> io::Result<()> {
    execute!(writer, PopKeyboardEnhancementFlags)
}

/// Re-enable focus reporting on resize, but not in response to a focus report.
pub(super) fn write_host_keyboard_protocol_refresh(
    writer: &mut impl io::Write,
    focus_reporting: bool,
) -> io::Result<()> {
    // Replace Herdr's stack entry. Repeated refreshes must not grow the stack.
    queue!(
        writer,
        PopKeyboardEnhancementFlags,
        PushKeyboardEnhancementFlags(host_keyboard_enhancement_flags()),
        EnableBracketedPaste
    )?;
    if focus_reporting {
        queue!(writer, EnableFocusChange)?;
    }
    writer.flush()
}
