//! Ordered native, default-color and legacy C1 replies from one PTY write.
//! Keep chunk offsets and native-reply suppression together; never reorder replies.

use bytes::Bytes;

use crate::terminal::osc_rgb_response;

use super::PaneCore;
use crate::pane::{
    osc::{DefaultColorEvent, DefaultColorQuery, DefaultColorTrackedEvent},
    xtgettcap::C1XtgettcapResponse,
};

impl PaneCore {
    pub(super) fn write_with_replies(&mut self, bytes: &[u8]) -> Vec<Bytes> {
        self.default_color_event_tracker.observe(bytes);
        self.c1_xtgettcap_tracker.observe(bytes);
        let in_progress_default_color_event = self.default_color_event_tracker.in_progress_event();
        let default_color_events = self.default_color_event_tracker.drain_pending();
        let c1_xtgettcap_responses = self.c1_xtgettcap_tracker.drain_pending();
        let write_started = crate::render_prof::timer();
        let mut terminal_responses = Vec::new();
        // Only legacy C1 replies need merging; ordinary XTGETTCAP remains native.
        let mut events: Vec<_> = default_color_events
            .into_iter()
            .map(OrderedColorOrC1Event::Color)
            .chain(
                c1_xtgettcap_responses
                    .into_iter()
                    .map(OrderedColorOrC1Event::C1),
            )
            .collect();
        events.sort_by_key(OrderedColorOrC1Event::end_offset);
        let mut written = 0;
        for event in events {
            let end_offset = event.end_offset().min(bytes.len());
            if matches!(&event, OrderedColorOrC1Event::C1(response) if response.suppress_native) {
                // Suppress only the unhook byte's replies, not earlier native queries.
                let prefix_end = end_offset.saturating_sub(1).max(written);
                if prefix_end > written {
                    self.terminal.write(&bytes[written..prefix_end]);
                    terminal_responses
                        .extend(self.terminal.take_responses().into_iter().map(Bytes::from));
                    written = prefix_end;
                }
            }
            let mut vt_responses = Vec::new();
            if end_offset > written {
                self.terminal.write(&bytes[written..end_offset]);
                vt_responses = self.terminal.take_responses();
                written = end_offset;
            }
            let replacement = match event {
                OrderedColorOrC1Event::Color(event) => {
                    let replacement = respond_to_default_color_event(self, event.event);
                    if replacement.is_some() {
                        remove_last_matching_vt_color_reply(&mut vt_responses, event.event);
                    }
                    replacement
                }
                OrderedColorOrC1Event::C1(response) => {
                    if response.suppress_native {
                        vt_responses.retain(|reply| {
                            !reply.starts_with(b"\x1bP1+r") && !reply.starts_with(b"\x1bP0+r")
                        });
                    }
                    (!response.suppress_native).then_some(response.bytes)
                }
            };
            terminal_responses.extend(vt_responses.into_iter().map(Bytes::from));
            terminal_responses.extend(replacement);
        }

        if written < bytes.len() {
            self.terminal.write(&bytes[written..]);
            let mut vt_responses = self.terminal.take_responses();
            if let Some(event) = in_progress_default_color_event {
                if default_color_event_response(self, event).is_some() {
                    remove_last_matching_vt_color_reply(&mut vt_responses, event);
                }
            }
            terminal_responses.extend(vt_responses.into_iter().map(Bytes::from));
        }
        crate::render_prof::duration_since("pty.vt_write", write_started);
        terminal_responses
    }
}

enum OrderedColorOrC1Event {
    Color(DefaultColorTrackedEvent),
    C1(C1XtgettcapResponse),
}

impl OrderedColorOrC1Event {
    fn end_offset(&self) -> usize {
        match self {
            Self::Color(event) => event.end_offset,
            Self::C1(response) => response.end_offset,
        }
    }
}

fn remove_last_matching_vt_color_reply(responses: &mut Vec<Vec<u8>>, event: DefaultColorEvent) {
    if let Some(index) = responses
        .iter()
        .rposition(|response| is_matching_vt_color_reply(response, event))
    {
        responses.remove(index);
    }
}

fn is_matching_vt_color_reply(response: &[u8], event: DefaultColorEvent) -> bool {
    let prefix = match event {
        DefaultColorEvent::Query(query) => format!("\x1b]{};rgb:", query.osc_number()),
        DefaultColorEvent::PaletteQuery(index) => format!("\x1b]4;{index};rgb:"),
        DefaultColorEvent::Set(_) | DefaultColorEvent::Reset(_) => return false,
    };
    response.starts_with(prefix.as_bytes())
        && (response.ends_with(b"\x07") || response.ends_with(b"\x1b\\"))
}

fn respond_to_default_color_event(core: &mut PaneCore, event: DefaultColorEvent) -> Option<Bytes> {
    match event {
        DefaultColorEvent::Query(_) | DefaultColorEvent::PaletteQuery(_) => {
            default_color_event_response(core, event)
        }
        DefaultColorEvent::Set(query) => {
            core.theme.mark_child_default_color_changed(query, true);
            None
        }
        DefaultColorEvent::Reset(query) => {
            core.theme.mark_child_default_color_changed(query, false);
            core.theme
                .apply_cached_host_default_color(&mut core.terminal, query);
            None
        }
    }
}

fn default_color_event_response(core: &mut PaneCore, event: DefaultColorEvent) -> Option<Bytes> {
    match event {
        DefaultColorEvent::Query(query) => default_color_query_response(query, core),
        DefaultColorEvent::PaletteQuery(index) => palette_color_query_response(index, core),
        DefaultColorEvent::Set(_) | DefaultColorEvent::Reset(_) => None,
    }
}

fn default_color_query_response(query: DefaultColorQuery, core: &mut PaneCore) -> Option<Bytes> {
    let color = match query {
        DefaultColorQuery::Foreground if !core.theme.child_foreground_changed => {
            core.theme.host.foreground.map(host_theme_color_to_vt)
        }
        DefaultColorQuery::Background if !core.theme.child_background_changed => {
            core.theme.host.background.map(host_theme_color_to_vt)
        }
        DefaultColorQuery::Cursor => cursor_color_query_color(core),
        _ => None,
    }?;
    Some(osc_rgb_response(
        &query.osc_number().to_string(),
        color.r,
        color.g,
        color.b,
    ))
}

fn cursor_color_query_color(core: &mut PaneCore) -> Option<crate::vt::RgbColor> {
    let host_foreground = core.theme.host.foreground;
    let child_foreground_changed = core.theme.child_foreground_changed;
    core.terminal.effective_cursor_color().or_else(|| {
        if child_foreground_changed {
            core.terminal.effective_foreground_color()
        } else {
            host_foreground
                .map(host_theme_color_to_vt)
                .or_else(|| core.terminal.effective_foreground_color())
        }
    })
}

fn palette_color_query_response(index: u8, core: &mut PaneCore) -> Option<Bytes> {
    let PaneCore {
        terminal,
        render_state,
        ..
    } = core;
    render_state.update(terminal);
    let colors = render_state.colors();
    let color = colors.palette[usize::from(index)];
    Some(osc_rgb_response(
        &format!("4;{index}"),
        color.r,
        color.g,
        color.b,
    ))
}

fn host_theme_color_to_vt(color: crate::terminal::RgbColor) -> crate::vt::RgbColor {
    crate::vt::RgbColor {
        r: color.r,
        g: color.g,
        b: color.b,
    }
}
