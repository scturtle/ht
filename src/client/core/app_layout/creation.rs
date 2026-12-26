//! App tab/space creation spawns once, then publishes via a layout CAS.
use super::{array_field, edit_document, install, read, validate_value, DocumentRpc};
use crate::{
    actions::{ActionResult, PaneTarget, TabCreateParams, WorkspaceCreateParams},
    client::core::{
        model::invalid, organization::validate_label, session::Session, transport::TERMINAL_LABEL,
    },
};
use serde_json::{json, Value};
use std::{
    collections::{hash_map::RandomState, HashMap},
    hash::{BuildHasher, Hasher},
    io,
};

fn id(prefix: &str) -> String {
    let random = || RandomState::new().build_hasher().finish();
    format!("{prefix}{:016x}{:016x}", random(), random())
}

struct NewTab {
    workspace: String,
    new_workspace: Option<NewSpace>,
    tab: String,
    pane: String,
    name: String,
}

struct NewSpace {
    name: String,
    only_if_empty: bool,
}

fn validate_creation(value: &Value, name: &str) -> io::Result<()> {
    validate_label(name)?;
    validate_value(value)
}

impl NewTab {
    fn plan(value: &Value, workspace: Option<&str>, name: String) -> io::Result<Self> {
        validate_creation(value, &name)?;
        let spaces = value["spaces"].as_array().map_or(&[][..], Vec::as_slice);
        let existing = match workspace {
            Some(workspace) => Some(
                spaces
                    .iter()
                    .find(|space| space["id"] == workspace)
                    .ok_or_else(|| invalid("workspace is no longer in the App layout"))?,
            ),
            None => spaces.first(),
        };
        let workspace = match existing {
            Some(space) => space["id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .ok_or_else(|| invalid("App workspace has no ID"))?
                .to_owned(),
            None => id("sp"),
        };
        let new_workspace = existing.is_none().then(|| NewSpace {
            name: String::new(),
            only_if_empty: true,
        });
        Ok(Self::new(workspace, new_workspace, name))
    }

    fn new(workspace: String, new_workspace: Option<NewSpace>, name: String) -> Self {
        Self {
            workspace,
            new_workspace,
            tab: id("tb"),
            pane: id("p"),
            name,
        }
    }

    fn append(&self, value: &mut Value, address: &str, folder: &str) -> io::Result<()> {
        if value.is_null() {
            *value = json!({});
        }
        let spaces = array_field(value, "spaces")?;
        let space = if let Some(new) = &self.new_workspace {
            // Do not overwrite a concurrently created workspace or silently
            // move the tab to someone else's workspace.
            if new.only_if_empty && !spaces.is_empty() {
                return Err(invalid("App layout gained a workspace; retry New Tab"));
            }
            let at = spaces.len();
            spaces.push(json!({"id":self.workspace,"name":new.name,"folder":folder,"tabs":[]}));
            &mut spaces[at]
        } else {
            spaces
                .iter_mut()
                .find(|space| space["id"] == self.workspace)
                .ok_or_else(|| invalid("workspace is no longer in the App layout"))?
        };
        let tabs = array_field(space, "tabs")?;
        tabs.push(json!({"id":self.tab,"name":self.name,"root":{
            "id":self.tab,"type":"row","children":[{
                "id":self.pane,"type":"block","content":{"terminal":address}
            }]
        }}));
        Ok(())
    }
}

fn publish(
    core: &mut impl DocumentRpc,
    current: (u64, Value),
    plan: &NewTab,
    address: &str,
    folder: &str,
) -> io::Result<(u64, Value)> {
    edit_document(core, current, |value| {
        plan.append(value, address, folder)?;
        Ok(true)
    })
}

impl Session {
    pub(in crate::client::core) fn seed_app_layout(&mut self) -> io::Result<()> {
        let current = read(&mut self.core)?;
        if current.0 != 0 || !current.1.is_null() {
            return self.refresh_shared().map(|_| ());
        }
        let plan = NewTab::plan(&current.1, None, String::new())?;
        let cwd = std::env::current_dir()?.to_string_lossy().into_owned();
        self.spawn_app_tab(current, plan, Some(cwd), HashMap::new(), true, None)?;
        Ok(())
    }

    pub(in crate::client::core) fn create_app_tab(
        &mut self,
        p: TabCreateParams,
    ) -> io::Result<ActionResult> {
        let current = read(&mut self.core)?;
        let plan = NewTab::plan(
            &current.1,
            p.workspace_id.as_deref(),
            p.label.unwrap_or_default(),
        )?;
        let cwd = p
            .cwd
            .or_else(|| self.app_spawn_cwd(&current.1, &plan.workspace));
        self.spawn_app_tab(current, plan, cwd, p.env, p.focus, None)?;
        Ok(ActionResult::Ok {})
    }

    pub(in crate::client::core) fn create_app_scrollback_tab(
        &mut self,
        p: PaneTarget,
    ) -> io::Result<ActionResult> {
        let id = self.target(&p.pane_id)?;
        let workspace = self
            .model
            .context(id)
            .ok_or_else(|| invalid("pane has no workspace"))?
            .0
            .id
            .clone();
        let cwd =
            super::super::metadata::current_cwd(&self.model.records[&id].facts).map(str::to_owned);
        let current = read(&mut self.core)?;
        let plan = NewTab::plan(&current.1, Some(&workspace), "Scrollback".into())?;
        // With history requested, Core may send navigation keys to stitch a
        // full-screen app's history. Export only the screen in that case.
        let lines = if self
            .views
            .get(&id)
            .is_some_and(|view| view.terminal.alternate_screen_active())
        {
            0
        } else {
            self.scrollback.scrollback_limit_lines
        };
        let result = self.core.request(
            "terminal.read",
            json!({"terminal": p.pane_id, "lines": lines}),
        )?;
        let text = result["text"]
            .as_str()
            .ok_or_else(|| invalid("Core terminal.read returned no text"))?;
        let file = crate::platform::ScrollbackFile::new(text)?;
        self.spawn_app_tab(current, plan, cwd, HashMap::new(), true, Some(file))?;
        Ok(ActionResult::Ok {})
    }

    pub(in crate::client::core) fn create_app_workspace(
        &mut self,
        p: WorkspaceCreateParams,
    ) -> io::Result<ActionResult> {
        let current = read(&mut self.core)?;
        let name = p.label.unwrap_or_default();
        validate_creation(&current.1, &name)?;
        if let Some(source) = &p.source_workspace_id {
            self.model.require_workspace(source)?;
        }
        let source = p
            .source_workspace_id
            .as_deref()
            .unwrap_or(&self.model.active_workspace);
        let cwd = p.cwd.or_else(|| self.app_spawn_cwd(&current.1, source));
        let plan = NewTab::new(
            id("sp"),
            Some(NewSpace {
                name,
                only_if_empty: false,
            }),
            String::new(),
        );
        self.spawn_app_tab(current, plan, cwd, p.env, p.focus, None)?;
        Ok(ActionResult::Ok {})
    }

    fn app_spawn_cwd(&self, value: &Value, workspace: &str) -> Option<String> {
        self.cwd_for_workspace(workspace).or_else(|| {
            value["spaces"]
                .as_array()?
                .iter()
                .find(|space| space["id"] == workspace)?["folder"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned)
        })
    }

    fn spawn_app_tab(
        &mut self,
        current: (u64, Value),
        plan: NewTab,
        cwd: Option<String>,
        env: HashMap<String, String>,
        focus: bool,
        editor_file: Option<crate::platform::ScrollbackFile>,
    ) -> io::Result<()> {
        let argv = editor_file.as_ref().map(|file| file.argv()).transpose()?;
        // Until the layout is confirmed, do not advertise the placement via
        // labels: the desktop App would independently adopt the new terminal.
        let facts = self.run_tab_program(cwd, env, argv.as_deref())?;
        if let Some(file) = editor_file {
            // The editor lives in Core, potentially longer than this client.
            // Hand it the file even if publishing the tab later fails.
            file.handoff();
        }
        let address = facts["address"]
            .as_str()
            .ok_or_else(|| invalid("new terminal lacks an address"))?
            .to_owned();
        let (version, value) = publish(
            &mut self.core,
            current,
            &plan,
            &address,
            facts["cwd"].as_str().unwrap_or_default(),
        )
        .map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("new App tab not confirmed; terminal {address} was left running: {error}"),
            )
        })?;
        install(
            &mut self.core,
            &mut self.model,
            (version, value),
            HashMap::from([(address.clone(), facts)]),
        )?;
        self.document_version = version;
        if focus {
            self.model.focus_tab(&plan.tab)?;
        }
        let labels = json!({"herdr.space":plan.workspace,"herdr.tab":plan.tab,"herdr.seen":"0"});
        if let Err(error) = self
            .core
            .request(TERMINAL_LABEL, json!({"terminal":address,"labels":labels}))
        {
            tracing::warn!(%error, %address, "new App tab is published but placement labels could not be set");
        }
        // A published tab must still be in the installed projection, including
        // for background creation where focus_tab did not validate the tab.
        self.model.require_tab(&plan.tab)?;
        self.model.require_pane_context(self.target(&address)?)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{tests::Rpc, DOCUMENT},
        *,
    };

    #[test]
    fn creation_and_projection_accept_more_than_128_live_terminals() {
        let mut doc = Value::Null;
        let mut terminals = Vec::new();
        for i in 0..130 {
            let address = format!("t{i}");
            NewTab::plan(&doc, None, String::new())
                .unwrap()
                .append(&mut doc, &address, "/tmp")
                .unwrap();
            terminals.push(json!({"address":address,"state":"live"}));
        }
        let mut core = Rpc([(
            "doc.get",
            json!({"name":DOCUMENT}),
            Ok(json!({"version":1,"value":doc})),
        )]
        .into());
        let (model, _) =
            super::super::bootstrap(&mut core, &json!({"terminals":terminals})).unwrap();
        assert_eq!(model.records.len(), 130);
        assert!(model.ended.is_empty());
        assert!(core.0.is_empty());
    }

    #[test]
    fn create_rebases_only_the_append_on_a_version_conflict() {
        let initial = json!({"spaces":[{"id":"space","name":"original","tabs":[
            {"id":"plugin","root":{"id":"mod","type":"block","content":{"mod":"example"}}}
        ]}]});
        let plan = NewTab::plan(&initial, Some("space"), String::new()).unwrap();
        let mut latest = initial.clone();
        latest["spaces"][0]["name"] = json!("concurrent rename");
        latest["spaces"][0]["tabs"][0]["future_field"] = json!({"preserve":true});
        let mut first = initial.clone();
        plan.append(&mut first, "t8", "").unwrap();
        let mut expected = latest.clone();
        expected["spaces"][0]["tabs"]
            .as_array_mut()
            .unwrap()
            .push(first["spaces"][0]["tabs"][1].clone());
        let mut core = Rpc([
            (
                "doc.set",
                json!({"name":DOCUMENT,"version":1,"value":first}),
                Err(io::Error::from(io::ErrorKind::WouldBlock)),
            ),
            (
                "doc.get",
                json!({"name":DOCUMENT}),
                Ok(json!({"version":2,"value":latest})),
            ),
            (
                "doc.set",
                json!({"name":DOCUMENT,"version":2,"value":expected}),
                Ok(json!({"version":3})),
            ),
        ]
        .into());
        assert_eq!(
            publish(&mut core, (1, initial), &plan, "t8", "").unwrap(),
            (3, expected)
        );
        assert!(core.0.is_empty());
    }

    #[test]
    fn create_does_not_retry_an_uncertain_write() {
        let plan = NewTab::plan(&Value::Null, None, String::new()).unwrap();
        let mut candidate = Value::Null;
        plan.append(&mut candidate, "t8", "/tmp").unwrap();
        let mut core = Rpc([(
            "doc.set",
            json!({"name":DOCUMENT,"version":0,"value":candidate}),
            Err(io::Error::from(io::ErrorKind::TimedOut)),
        )]
        .into());
        assert_eq!(
            publish(&mut core, (0, Value::Null), &plan, "t8", "/tmp")
                .unwrap_err()
                .kind(),
            io::ErrorKind::TimedOut
        );
        assert!(core.0.is_empty());
    }
}
