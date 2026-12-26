//! Client projection of Core-backed organization; program addresses stay opaque.
use super::{
    organization::{self, Organization},
    tab_layout::TabLayout,
};
use crate::{actions, layout::PaneId};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    io,
};

pub(super) struct Record {
    pub address: String,
    pub facts: Value,
    /// Sequence of the last projected agent state transition, not the last
    /// terminal event. Metadata must not acknowledge an unread completion.
    pub status_change_seq: u64,
}

pub(super) struct Model {
    pub boot: String,
    pub revision: u64,
    pub records: HashMap<PaneId, Record>,
    /// Confirmed exits still referenced by this document (e.g. in an App split).
    /// Rebuilt on each projection, not a history of every terminal ever closed.
    pub ended: HashSet<String>,
    pub organization: Organization<TabLayout>,
    pub active_workspace: String,
    pub active_tabs: HashMap<String, String>,
    // Oldest to newest, with each currently projected pane present at most once.
    focus_history: Vec<PaneId>,
}

pub(super) fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

pub(super) fn status(facts: &Value) -> actions::AgentStatus {
    match facts["status"]["state"].as_str() {
        Some("working") => actions::AgentStatus::Working,
        Some("blocked" | "error") => actions::AgentStatus::Blocked,
        Some("idle") => actions::AgentStatus::Idle,
        Some("done") => actions::AgentStatus::Done,
        _ => actions::AgentStatus::Unknown,
    }
}

/// Only definitive program termination closes membership. A disconnected stream,
/// pending restart, server stop or missing record is not evidence of shell exit.
pub(super) fn program_completed(facts: &Value) -> bool {
    facts["state"] == "finished"
        && matches!(
            facts["reason"].as_str(),
            Some("exited" | "killed" | "signaled")
        )
}

impl Model {
    pub fn new(boot: String) -> Self {
        Self {
            boot,
            revision: 1,
            records: HashMap::new(),
            ended: HashSet::new(),
            organization: Organization {
                workspaces: Vec::new(),
            },
            active_workspace: String::new(),
            active_tabs: HashMap::new(),
            focus_history: Vec::new(),
        }
    }
    pub fn id(&self, address: &str) -> Option<PaneId> {
        self.records
            .iter()
            .find_map(|(id, r)| (r.address == address).then_some(*id))
    }
    pub fn active_tab(&self) -> Option<&str> {
        self.active_tabs
            .get(&self.active_workspace)
            .map(String::as_str)
    }
    pub fn layout(&self) -> Option<&TabLayout> {
        self.workspace_layout(&self.active_workspace)
    }
    pub fn workspace_layout(&self, id: &str) -> Option<&TabLayout> {
        let active = self.active_tabs.get(id)?;
        self.organization
            .workspaces
            .iter()
            .find(|w| w.id == id)?
            .tabs
            .iter()
            .find(|t| &t.id == active)
            .map(|t| &t.panes)
    }
    pub fn tab_layout(&self, tab: &str) -> Option<&TabLayout> {
        self.all_layouts()
            .find_map(|(id, layout)| (id == tab).then_some(layout))
    }
    pub fn tab_layout_mut(&mut self, tab: &str) -> Option<&mut TabLayout> {
        self.organization
            .workspaces
            .iter_mut()
            .flat_map(|w| &mut w.tabs)
            .find(|t| t.id == tab)
            .map(|t| &mut t.panes)
    }
    pub fn focused(&self) -> Option<PaneId> {
        self.layout().map(TabLayout::focused)
    }
    pub fn context(
        &self,
        id: PaneId,
    ) -> Option<(
        &organization::Workspace<TabLayout>,
        &organization::Tab<TabLayout>,
    )> {
        self.organization.workspaces.iter().find_map(|w| {
            w.tabs
                .iter()
                .find(|t| t.panes.pane_ids().contains(&id))
                .map(|t| (w, t))
        })
    }
    pub fn all_layouts(&self) -> impl Iterator<Item = (&str, &TabLayout)> {
        self.organization
            .workspaces
            .iter()
            .flat_map(|w| &w.tabs)
            .map(|t| (t.id.as_str(), &t.panes))
    }
    pub fn require_workspace(&self, id: &str) -> io::Result<()> {
        if !self.organization.workspaces.iter().any(|w| w.id == id) {
            return Err(invalid("Core workspace not found"));
        }
        Ok(())
    }

    pub fn require_tab(&self, id: &str) -> io::Result<()> {
        self.tab_layout(id)
            .ok_or_else(|| invalid("Core tab not found"))?;
        Ok(())
    }

    pub fn require_pane_context(&self, id: PaneId) -> io::Result<()> {
        self.context(id)
            .ok_or_else(|| invalid("pane has no workspace"))?;
        Ok(())
    }

    pub fn focus_workspace(&mut self, id: &str) -> io::Result<()> {
        self.require_workspace(id)?;
        self.active_workspace = id.into();
        self.record_focus();
        self.revision += 1;
        Ok(())
    }

    fn select_tab(&mut self, id: &str) -> io::Result<()> {
        let workspace = self
            .organization
            .workspaces
            .iter()
            .find(|w| w.tabs.iter().any(|t| t.id == id))
            .ok_or_else(|| invalid("Core tab not found"))?;
        self.active_workspace = workspace.id.clone();
        self.active_tabs.insert(workspace.id.clone(), id.into());
        Ok(())
    }

    pub fn focus_tab(&mut self, id: &str) -> io::Result<()> {
        self.select_tab(id)?;
        self.record_focus();
        self.revision += 1;
        Ok(())
    }

    fn select_pane(&mut self, id: PaneId) -> io::Result<()> {
        let tab = self
            .context(id)
            .map(|(_, t)| t.id.clone())
            .ok_or_else(|| invalid("pane not found"))?;
        self.select_tab(&tab)?;
        if let Some(layout) = self.tab_layout_mut(&tab) {
            layout.focus_pane(id);
        }
        Ok(())
    }

    pub fn focus(&mut self, id: PaneId) -> io::Result<()> {
        // Select the tab and its requested pane as one focus transition.
        self.select_pane(id)?;
        self.record_focus();
        self.revision += 1;
        Ok(())
    }

    pub fn focus_previous(&mut self) -> io::Result<()> {
        let current = self.focused();
        if let Some(id) = self
            .focus_history
            .iter()
            .rev()
            .copied()
            .find(|id| Some(*id) != current)
        {
            self.focus(id)?;
        }
        Ok(())
    }

    fn record_focus(&mut self) {
        let Some(id) = self.focused() else {
            return;
        };
        if self.focus_history.last() != Some(&id) {
            self.focus_history.retain(|pane| *pane != id);
            self.focus_history.push(id);
        }
    }

    fn restore_surviving_focus(&mut self, previous: Option<PaneId>) {
        self.focus_history
            .retain(|id| self.records.contains_key(id));
        let target = previous
            .filter(|id| self.records.contains_key(id))
            .or_else(|| self.focus_history.last().copied());
        if let Some(id) = target.filter(|id| Some(*id) != self.focused()) {
            let _ = self.select_pane(id);
        }
        self.record_focus();
    }

    pub(super) fn focus_history_addresses(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.focus_history
            .iter()
            .filter_map(|id| self.records.get(id).map(|record| record.address.as_str()))
    }

    pub(super) fn restore_focus_history<'a>(
        &mut self,
        addresses: impl DoubleEndedIterator<Item = &'a str>,
    ) {
        // Addresses, unlike projection-local PaneIds, survive reattach.
        let mut seen = HashSet::new();
        self.focus_history = addresses
            .rev()
            .filter_map(|address| self.id(address))
            .filter(|id| seen.insert(*id))
            .collect();
        self.focus_history.reverse();
        if let Some(id) = self.focus_history.last().copied() {
            let _ = self.select_pane(id);
        }
        self.record_focus();
    }

    pub fn remove(&mut self, id: PaneId) {
        let Some(tab) = self.context(id).map(|(_, t)| t.id.clone()) else {
            return;
        };
        let previous_focus = self.focused();
        // The original closed workspaces by index and selected the workspace that
        // took the closed one's position, clamped to the last. Record that
        // position before anything shifts.
        let active_index = self
            .organization
            .workspaces
            .iter()
            .position(|w| w.id == self.active_workspace);
        if self
            .tab_layout(&tab)
            .is_some_and(|l| l.pane_ids().len() == 1)
        {
            for workspace in &mut self.organization.workspaces {
                workspace.tabs.retain(|t| t.id != tab);
            }
            self.organization.workspaces.retain(|w| !w.tabs.is_empty());
        } else if let Some(layout) = self.tab_layout_mut(&tab) {
            layout.remove(id);
        }
        if let Some(record) = self.records.remove(&id) {
            self.ended.insert(record.address);
        }
        self.repair_focus(active_index);
        self.restore_surviving_focus(previous_focus);
        self.revision += 1;
    }
    fn repair_focus(&mut self, active_index: Option<usize>) {
        self.active_tabs
            .retain(|key, _| self.organization.workspaces.iter().any(|w| &w.id == key));
        for w in &self.organization.workspaces {
            if !self
                .active_tabs
                .get(&w.id)
                .is_some_and(|id| w.tabs.iter().any(|t| &t.id == id))
            {
                if let Some(tab) = w.tabs.first() {
                    self.active_tabs.insert(w.id.clone(), tab.id.clone());
                }
            }
        }
        if self
            .organization
            .workspaces
            .iter()
            .any(|w| w.id == self.active_workspace)
        {
            return;
        }
        // Original `close_workspaces`: keep the position, clamp into range. That
        // selects the workspace that moved into the closed slot, or the new last
        // one when the closed workspace was last.
        let len = self.organization.workspaces.len();
        self.active_workspace = if len == 0 {
            String::new()
        } else {
            self.organization.workspaces[active_index.unwrap_or(0).min(len - 1)]
                .id
                .clone()
        };
    }

    /// Install the validated App projection, preserving surviving records and focus.
    pub(super) fn install_projection(
        &mut self,
        doc: Organization<Vec<String>>,
        facts: &HashMap<String, Value>,
    ) -> io::Result<()> {
        let ids: HashMap<_, _> = self
            .records
            .iter()
            .map(|(&id, record)| (record.address.as_str(), id))
            .collect();
        let mut retained = HashSet::new();
        let mut added = Vec::new();
        let organization = doc.resolve(|tab, addresses| {
            let panes = addresses
                .into_iter()
                .map(|address| {
                    if let Some(&id) = ids.get(address.as_str()) {
                        retained.insert(id);
                        return Ok(id);
                    }
                    let facts = facts
                        .get(&address)
                        .ok_or_else(|| invalid(format!("Core facts missing for {address}")))?
                        .clone();
                    let id = PaneId::alloc();
                    added.push((
                        id,
                        Record {
                            address,
                            facts,
                            status_change_seq: 0,
                        },
                    ));
                    Ok(id)
                })
                .collect::<io::Result<Vec<_>>>()?;
            TabLayout::new(panes, self.tab_layout(tab).map(TabLayout::focused))
        })?;

        // Nothing in the model changes until the new projection is complete.
        let previous_focus = self.focused();
        let active_index = self
            .organization
            .workspaces
            .iter()
            .position(|w| w.id == self.active_workspace);
        self.records.retain(|id, _| retained.contains(id));
        self.records.extend(added);
        self.organization = organization;
        self.repair_focus(active_index);
        self.restore_surviving_focus(previous_focus);
        self.revision += 1;
        Ok(())
    }
}

#[cfg(test)]
include!("model_tests.rs");
