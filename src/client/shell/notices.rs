use super::*;
use ratatui::{
    text::{Line, Span},
    widgets::{Block, Borders, Clear, Paragraph, Widget},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum NoticeKind {
    Clipboard,
    Rejected,
    Timeout,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct NoticeKey {
    pub(super) boot_id: String,
    pub(super) kind: NoticeKind,
    pub(super) code: String,
}

pub(super) struct VisibleNotice {
    pub(super) key: NoticeKey,
    pub(super) title: String,
    pub(super) body: String,
    pub(super) deadline: std::time::Instant,
}

impl ClientShellState {
    pub(crate) fn show_copy_notice(&mut self) -> bool {
        self.config.toast.clipboard_enabled
            && self.push_notice(
                NoticeKind::Clipboard,
                "clipboard",
                "copied to clipboard",
                "",
            )
    }

    pub(super) fn push_notice(
        &mut self,
        kind: NoticeKind,
        code: impl Into<String>,
        title: impl Into<String>,
        body: impl Into<String>,
    ) -> bool {
        let key = NoticeKey {
            boot_id: self
                .endpoint
                .snapshot
                .as_deref()
                .map(|snapshot| snapshot.boot_id.clone())
                .unwrap_or_else(|| "disconnected".to_owned()),
            kind,
            code: code.into(),
        };
        let body = body.into();
        match kind {
            NoticeKind::Clipboard => {}
            NoticeKind::Rejected => {
                if self
                    .visible_notice
                    .as_ref()
                    .is_some_and(|notice| notice.key == key && notice.body == body)
                {
                    return false;
                }
            }
            NoticeKind::Timeout | NoticeKind::Unavailable => {
                if !self.seen_notices.insert(key.clone()) {
                    return false;
                }
            }
        }
        self.visible_notice = Some(VisibleNotice {
            key,
            title: title.into(),
            body,
            deadline: std::time::Instant::now() + self.config.toast.duration(),
        });
        true
    }

    pub(super) fn render_notice(
        &self,
        buffer: &mut Buffer,
        layout: ClientShellLayout,
        offset: u16,
    ) -> Rect {
        let Some(notice) = self.visible_notice.as_ref() else {
            return Rect::default();
        };
        render_toast(
            buffer,
            layout.pane_surface,
            self.config.toast.position,
            notice,
            offset,
            &self.config.palette,
        )
    }

    pub(crate) fn tick_notice(&mut self, now: std::time::Instant) -> bool {
        self.visible_notice
            .take_if(|notice| now >= notice.deadline)
            .is_some()
    }
}

fn render_toast(
    buffer: &mut Buffer,
    area: Rect,
    position: crate::config::ToastPosition,
    notice: &VisibleNotice,
    top_offset: u16,
    palette: &Palette,
) -> Rect {
    let title = notice.title.as_str();
    let body = notice.body.as_str();
    let dot_color = match notice.key.kind {
        NoticeKind::Clipboard => palette.green,
        NoticeKind::Rejected => palette.red,
        NoticeKind::Timeout | NoticeKind::Unavailable => palette.yellow,
    };
    if area.is_empty() {
        return Rect::default();
    }
    let content_width = unicode_width::UnicodeWidthStr::width(title)
        .max(unicode_width::UnicodeWidthStr::width(body))
        .saturating_add(if notice.key.kind == NoticeKind::Clipboard {
            4
        } else {
            6
        });
    let width = u16::try_from(content_width).unwrap_or(u16::MAX);
    let height = if body.is_empty() { 3 } else { 4 };
    let rect = crate::ui::toast_rect(area, width, height, top_offset, position);
    Clear.render(rect, buffer);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(
            Style::default().fg(if notice.key.kind == NoticeKind::Clipboard {
                dot_color
            } else {
                palette.overlay0
            }),
        )
        .style(Style::default().bg(palette.panel_bg));
    let inner = block.inner(rect);
    block.render(rect, buffer);
    Paragraph::new(Line::from(vec![
        Span::styled("●", Style::default().fg(dot_color)),
        Span::raw(" "),
        Span::styled(
            title,
            Style::default()
                .fg(palette.text)
                .add_modifier(Modifier::BOLD),
        ),
    ]))
    .render(Rect::new(inner.x, inner.y, inner.width, 1), buffer);
    if !body.is_empty() && inner.height > 1 {
        Paragraph::new(Line::from(Span::styled(
            body,
            Style::default().fg(palette.overlay0),
        )))
        .render(
            Rect::new(
                inner.x.saturating_add(2),
                inner.y + 1,
                inner.width.saturating_sub(2),
                1,
            ),
            buffer,
        );
    }
    rect
}
