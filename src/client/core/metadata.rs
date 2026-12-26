//! Shared terminal metadata through existing Core APIs, not TUI-owned storage.
use super::{model::invalid, session::Session, transport::TERMINAL_LABEL};
use crate::actions;
use serde_json::{json, Value};
use std::io;

const DISPLAY_NAME: &str = "herdr.display_name";

/// Public Core snapshots expose the current cwd under foreground, not the
/// launch cwd. Event-derived last_cwd survives a later null foreground.
pub(super) fn current_cwd(facts: &Value) -> Option<&str> {
    facts["foreground"]["cwd"]
        .as_str()
        .or_else(|| facts["last_cwd"].as_str())
        .or_else(|| facts["cwd"].as_str())
}

pub(super) fn pane_label(facts: &Value) -> Option<String> {
    manual_pane_label(facts["labels"][DISPLAY_NAME].as_str())
}

/// A blank manual label restores automatic presentation.
fn manual_pane_label(label: Option<&str>) -> Option<String> {
    label
        .map(str::trim)
        .filter(|label| !label.is_empty())
        .map(str::to_owned)
}

impl Session {
    pub(super) fn rename_pane(
        &mut self,
        params: actions::PaneRenameParams,
    ) -> io::Result<actions::ActionResult> {
        let id = self.target(&params.pane_id)?;
        let address = self.model.records[&id].address.clone();
        let label = manual_pane_label(params.label.as_deref());
        // Existing Core contract: an empty value removes this key. No input,
        // program identity change, document CAS, PTY action or local persistence.
        let mut facts = self.core.request(
            TERMINAL_LABEL,
            json!({
                "terminal": address, "labels": {DISPLAY_NAME: label.unwrap_or_default()}
            }),
        )?;
        if facts["address"] != address {
            return Err(invalid("Core renamed terminal identity changed"));
        }
        // The RPC may have overtaken queued status events. Only install the
        // labels here; the ordered event stream owns agent state transitions.
        let record = self
            .model
            .records
            .get_mut(&id)
            .ok_or_else(|| invalid("Core pane not found"))?;
        record.facts["labels"] = facts["labels"].take();
        self.model.revision += 1;
        self.snapshot_dirty = true;
        self.model.require_pane_context(id)?;
        Ok(actions::ActionResult::Ok {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_cwd_prefers_public_foreground_and_preserves_event_fallbacks() {
        for (facts, expected) in [
            (
                json!({"cwd":"/launch","last_cwd":"/stale","foreground":{"cwd":"/actual"}}),
                Some("/actual"),
            ),
            (
                json!({"cwd":"/launch","last_cwd":"/last","foreground":null}),
                Some("/last"),
            ),
            (json!({"cwd":"/launch","foreground":null}), Some("/launch")),
            (
                json!({"foreground":{"pid":12},"cwd":"/launch"}),
                Some("/launch"),
            ),
            (json!({}), None),
        ] {
            assert_eq!(current_cwd(&facts), expected, "{facts}");
        }
    }

    #[test]
    fn blank_manual_names_restore_automatic_labels() {
        for label in [None, Some(""), Some(" \t\n"), Some("\u{3000}")] {
            assert_eq!(manual_pane_label(label), None);
        }
        assert_eq!(
            manual_pane_label(Some("  中文 pane  ")).as_deref(),
            Some("中文 pane")
        );
        assert_eq!(
            pane_label(&json!({"labels":{DISPLAY_NAME:"  custom  "}})).as_deref(),
            Some("custom")
        );
    }
}
