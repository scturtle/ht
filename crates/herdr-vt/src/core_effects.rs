//! Only the Core answers normal PTY queries. Image replies are arbitrated by the relay.
use qwertty_term_vt::{
    osc::ProgramStatusReport,
    stream::{Attributes, ColorScheme, EffectKind, Effects, Size, TerminalHandler},
};

#[derive(Clone, Debug, PartialEq)]
pub struct StatusReport {
    pub state: &'static str,
    pub kind: Option<&'static str>,
    pub progress: Option<u8>,
    pub id: String,
    pub app: String,
    pub title: String,
    pub message: String,
}

pub(super) struct Host {
    pub responses: Vec<u8>,
    pub statuses: Vec<StatusReport>,
    pub title_changed: bool,
    pub cell: (u32, u32),
    pub dark: bool,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            responses: Vec::new(),
            statuses: Vec::new(),
            title_changed: false,
            cell: (10, 20),
            dark: true,
        }
    }
}

impl Effects for Host {
    fn supports(&self, kind: EffectKind) -> bool {
        use EffectKind::*;
        matches!(
            kind,
            WritePty | Size | DeviceAttributes | ProgramStatus | TitleChanged | ColorScheme
        )
    }

    fn write_pty(&mut self, _: &mut TerminalHandler, bytes: &[u8]) {
        // XTGETTCAP belongs to the viewer, which knows its capabilities.
        // Leave the request unanswered so the relay forwards it intact.
        if !bytes.starts_with(b"\x1bP1+r") && !bytes.starts_with(b"\x1bP0+r") {
            self.responses.extend_from_slice(bytes);
        }
    }

    fn title_changed(&mut self, _: &mut TerminalHandler) {
        self.title_changed = true;
    }

    fn program_status(&mut self, _: &mut TerminalHandler, r: &ProgramStatusReport) {
        self.statuses.push(StatusReport {
            state: r.state.as_str(),
            kind: r.kind().map(|k| k.as_str()),
            progress: r.progress(),
            id: r.id().unwrap_or_default().to_owned(),
            app: r.app().unwrap_or_default().to_owned(),
            title: r.title().unwrap_or_default(),
            message: r.msg().unwrap_or_default(),
        });
    }

    fn size(&mut self, ctx: &mut TerminalHandler) -> Option<Size> {
        Some(Size {
            rows: ctx.terminal.rows(),
            columns: ctx.terminal.cols(),
            cell_width: self.cell.0,
            cell_height: self.cell.1,
        })
    }

    fn color_scheme(&mut self, _: &mut TerminalHandler) -> Option<ColorScheme> {
        Some(if self.dark {
            ColorScheme::Dark
        } else {
            ColorScheme::Light
        })
    }

    fn device_attributes(&mut self, _: &mut TerminalHandler) -> Option<Attributes> {
        Some(Attributes {
            firmware_version: 10,
            ..Default::default()
        })
    }
}
