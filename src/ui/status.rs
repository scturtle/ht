use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Modifier, Style},
    text::Span,
    widgets::{Clear, Paragraph, Widget},
};

use super::widgets::panel_contrast_fg;
use crate::{config::ToastPosition, ui::Palette};

pub(crate) fn toast_rect(
    area: Rect,
    width: u16,
    height: u16,
    offset_rows: u16,
    position: ToastPosition,
) -> Rect {
    if area.is_empty() {
        return Rect::default();
    }

    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = match position {
        ToastPosition::TopLeft | ToastPosition::BottomLeft => area.x,
        ToastPosition::TopCenter | ToastPosition::BottomCenter => {
            area.x + area.width.saturating_sub(width) / 2
        }
        ToastPosition::TopRight | ToastPosition::BottomRight => {
            area.x + area.width.saturating_sub(width)
        }
    };
    let y = match position {
        ToastPosition::TopLeft | ToastPosition::TopCenter | ToastPosition::TopRight => {
            area.y + offset_rows.min(area.height - height)
        }
        ToastPosition::BottomLeft | ToastPosition::BottomCenter | ToastPosition::BottomRight => {
            area.y
                + area
                    .height
                    .saturating_sub(height.saturating_add(offset_rows))
        }
    };
    Rect::new(x, y, width, height)
}

pub(crate) fn render_config_diagnostic_buffer(
    buffer: &mut Buffer,
    area: Rect,
    message: &str,
    palette: &Palette,
    mut covered: impl FnMut(Rect),
) -> u16 {
    let style = Style::default()
        .fg(panel_contrast_fg(palette))
        .bg(palette.yellow)
        .add_modifier(Modifier::BOLD);
    let mut rendered_rows = 0u16;

    for (row, line) in message
        .lines()
        .filter(|line| !line.trim().is_empty())
        .take(area.height as usize)
        .enumerate()
    {
        let text = format!(" {line} ");
        let width = (text.len() as u16).min(area.width);
        let diagnostic_area = Rect::new(
            area.x + area.width.saturating_sub(width),
            area.y + row as u16,
            width,
            1,
        );

        covered(diagnostic_area);
        Clear.render(diagnostic_area, buffer);
        Paragraph::new(Span::styled(text, style)).render(diagnostic_area, buffer);
        rendered_rows = rendered_rows.saturating_add(1);
    }

    rendered_rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_rect_uses_configured_position() {
        let area = Rect::new(10, 20, 100, 40);

        let top = toast_rect(area, 23, 3, 0, ToastPosition::TopCenter);
        assert_eq!(top.y, area.y);
        assert_eq!(top.x, area.x + area.width.saturating_sub(top.width) / 2);

        let bottom = toast_rect(area, 23, 3, 0, ToastPosition::BottomCenter);
        assert_eq!(bottom.bottom(), area.bottom());
        assert_eq!(
            bottom.x,
            area.x + area.width.saturating_sub(bottom.width) / 2
        );
    }
}
