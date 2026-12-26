//! Ordered Core invalidations and presentation streams. No implicit adoption.
use super::super::{model::status, transport::DATA};
use super::view;
use super::*;

impl Session {
    pub fn consume(&mut self, frame: Frame) -> io::Result<Vec<CoreEvent>> {
        let mut messages = Vec::new();
        if Some(frame.channel) == self.core.events_channel && frame.kind == DATA {
            if self.events.len() + frame.payload.len() > 2 * 1024 * 1024 {
                return Err(invalid("Core event exceeds 2 MiB"));
            }
            self.events.extend_from_slice(&frame.payload);
            while let Some(end) = self.events.iter().position(|b| *b == b'\n') {
                let event: Value = serde_json::from_slice(&self.events[..end])?;
                self.events.drain(..=end);
                let p = &event["params"];
                if event["method"] == "missed" {
                    let seq = p["seq"]
                        .as_u64()
                        .ok_or_else(|| invalid("missed snapshot lacks sequence"))?;
                    if seq >= self.seq {
                        self.seq = seq;
                        let terminals = p["terminals"]
                            .as_array()
                            .ok_or_else(|| invalid("missed snapshot lacks terminals"))?;
                        for terminal in terminals {
                            self.reconcile(terminal.clone(), seq)?;
                        }
                    }
                    // The missed snapshot does NOT include documents.
                    self.refresh_shared()?;
                    self.sync_views()?;
                    self.snapshot_dirty = true;
                    continue;
                }
                if event["method"] != "event" {
                    continue;
                }
                let seq = p["seq"]
                    .as_u64()
                    .ok_or_else(|| invalid("Core event lacks sequence"))?;
                if seq <= self.seq {
                    continue;
                }
                self.seq = seq;
                if p["type"] == "doc" {
                    if p["data"]["name"] == super::super::app_layout::DOCUMENT
                        && self.refresh_shared()?
                    {
                        self.sync_views()?;
                    }
                    continue;
                }
                let Some(address) = p["terminal"].as_str() else {
                    continue;
                };
                let Some(id) = self.model.id(address) else {
                    // Even a tagged live terminal is not membership. Only the CAS
                    // document may introduce it, so failed creates cannot reinsert panes.
                    continue;
                };
                if p["type"] == "removed" {
                    self.reconcile(json!({"address":address,"reason":"removed"}), seq)?;
                    continue;
                }
                let mut terminal = self.model.records[&id].facts.clone();
                if p["data"]["record"].is_object() {
                    terminal = p["data"]["record"].clone();
                }
                if let Some(target) = terminal.as_object_mut() {
                    match p["type"].as_str() {
                        // A turn's state is the program's OSC 7501 word, NOT
                        // terminal lifecycle state (live/finished). Flattening
                        // done/blocked/null here closes a still-running view.
                        Some("turn") => {
                            if let Some(turn) = p["data"].get("turn") {
                                target.insert("turn".into(), turn.clone());
                            }
                        }
                        // Foreground PID/argv/cwd describe a nested process,
                        // not the terminal's original program. Null clears it;
                        // Core preserves the last known cwd when it disappears.
                        Some("foreground") => {
                            if let Some(cwd) = p["data"]["cwd"].as_str() {
                                target.insert("last_cwd".into(), json!(cwd));
                            }
                            target.insert("foreground".into(), p["data"].clone());
                        }
                        _ => {
                            if let Some(data) = p["data"].as_object() {
                                for (key, value) in data {
                                    if key != "record" {
                                        target.insert(key.clone(), value.clone());
                                    }
                                }
                            }
                        }
                    }
                }
                if matches!(p["type"].as_str(), Some("lost" | "restarted")) {
                    self.close_view(id)?;
                }
                if matches!(p["type"].as_str(), Some("finished" | "lost" | "restarted")) {
                    // In particular, `lost` can still be live with a pending Core
                    // restart. Read Core's facts rather than inventing lifecycle/status.
                    terminal = super::super::shared::terminal_facts(&mut self.core, address)?;
                }
                self.reconcile(terminal, seq)?;
            }
        } else if let Some(id) = self.channels.get(&frame.channel).copied() {
            let cells = self.cells;
            let visible = self.views.get(&id).is_some_and(|view| view.visible);
            if let Some(view) = self.views.get_mut(&id) {
                let old_deadline = view.synchronized_deadline();
                let outcome = view::apply_frame(view, id, frame.kind, &frame.payload, cells)?;
                match outcome {
                    Some(view::FrameOutcome::Output(result)) => {
                        super::super::effects::append(
                            result.terminal_bells,
                            result.clipboard_writes,
                            &mut messages,
                        );
                        for response in result.terminal_responses {
                            self.core.send(view.channel, AUTOMATIC_INPUT, &response)?;
                        }
                        self.dirty |= result.request_render;
                    }
                    Some(view::FrameOutcome::Changed) => self.dirty |= visible,
                    None => {}
                }
                if old_deadline != view.synchronized_deadline() {
                    self.update_synchronized_deadline();
                }
            }
        }
        self.core.credit(&frame)?;
        Ok(messages)
    }

    fn reconcile(&mut self, facts: Value, seq: u64) -> io::Result<()> {
        let address = facts["address"]
            .as_str()
            .ok_or_else(|| invalid("terminal event lacks address"))?;
        let Some(id) = self.model.id(address) else {
            return Ok(());
        };
        let ready = facts["state"] == "live" && facts["pid"].as_u64().is_some();
        if app_layout::terminal_ended(&facts) {
            let focused = self.model.focused() == Some(id);
            self.model.remove(id);
            let current = app_layout::read(&mut self.core)?;
            app_layout::cleanup(&mut self.core, current, &self.model.ended);
            self.snapshot_dirty = true;
            self.sync_views()?;
            if focused {
                self.save()?;
            }
            return Ok(());
        }
        let record = self
            .model
            .records
            .get_mut(&id)
            .ok_or_else(|| invalid("Core record missing"))?;
        // Core emits `turn` after a completion. Keep the completion's identity
        // through that event, repeated reports and missed-event snapshots.
        if status(&record.facts) != status(&facts) {
            record.status_change_seq = seq;
        }
        record.facts = facts;
        self.model.revision += 1;
        self.snapshot_dirty = true;
        if !ready {
            if let Some(view) = self.views.get_mut(&id) {
                let had_deadline = view.synchronized_deadline().is_some();
                view.close();
                self.dirty |= view.visible;
                if had_deadline {
                    self.update_synchronized_deadline();
                }
            }
            if self.last_focus == Some(id) {
                self.last_focus = None;
            }
        } else if self.views.get(&id).is_none_or(|v| v.closed) {
            self.attach(id, self.model.focused() == Some(id))?;
            self.sync_size()?;
            self.focus()?;
        }
        Ok(())
    }
}
