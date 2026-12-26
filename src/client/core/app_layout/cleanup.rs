//! Reclaim terminal-only tabs without editing the geometry of any surviving tab.
use super::{edit_document, DocumentRpc};
use serde_json::Value;
use std::collections::HashSet;

/// Unlike the display projection, deletion must account for *every* child.
/// An empty container, a plugin or an unknown node is not a closed terminal.
fn entirely_ended(node: &Value, ended: &HashSet<String>) -> bool {
    if node["closable"] == false {
        return false;
    }
    match node["type"].as_str() {
        Some("block") => node["content"].as_object().is_some_and(|content| {
            content.len() == 1
                && node["content"]["terminal"]
                    .as_str()
                    .is_some_and(|address| ended.contains(address))
        }),
        Some("row" | "column" | "stack") => node["children"].as_array().is_some_and(|children| {
            !children.is_empty() && children.iter().all(|child| entirely_ended(child, ended))
        }),
        _ => false,
    }
}

fn remove_ended_tabs(value: &mut Value, ended: &HashSet<String>) -> bool {
    let Some(spaces) = value.get_mut("spaces").and_then(Value::as_array_mut) else {
        return false;
    };
    let mut changed = false;
    for space in spaces {
        // Even an empty Space owns its folder, name and App preferences. Only
        // an explicit workspace close removes it.
        if let Some(tabs) = space.get_mut("tabs").and_then(Value::as_array_mut) {
            let before = tabs.len();
            tabs.retain(|tab| tab["closable"] == false || !entirely_ended(&tab["root"], ended));
            changed |= tabs.len() != before;
        }
    }
    changed
}

pub(in crate::client::core) fn cleanup(
    core: &mut impl DocumentRpc,
    current: (u64, Value),
    ended: &HashSet<String>,
) {
    if ended.is_empty() {
        return;
    }
    // Re-evaluate the whole tab after a conflict: another client may have added
    // a live pane. Never advance the installed version past an unseen edit;
    // the normal doc notification installs the result, including any rebase.
    if let Err(error) = edit_document(core, current, |value| Ok(remove_ended_tabs(value, ended))) {
        tracing::warn!(%error, "could not clean up ended App tabs; will reconcile on next layout read");
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{bootstrap, refresh, tests::Rpc, DOCUMENT},
        *,
    };
    use serde_json::json;
    use std::io;

    fn block(address: &str) -> Value {
        json!({"type":"block","content":{"terminal":address}})
    }

    fn read_reply(version: u64, value: &Value) -> (&'static str, Value, io::Result<Value>) {
        (
            "doc.get",
            json!({"name":DOCUMENT}),
            Ok(json!({"version":version,"value":value})),
        )
    }

    #[test]
    fn attach_reclaims_old_tabs_but_never_rewrites_surviving_geometry() {
        let mut before = json!({"extra":7,"spaces":[
            {"id":"s","future":true,"tabs":[
                {"id":"mixed","root":{"type":"row","weights":[1,2],"children":[block("gone"),block("live")]}},
                {"id":"pending","root":block("recovering")},
                {"id":"protected","root":{"type":"block","content":{"terminal":"gone"},"closable":false}},
                {"id":"plugin","root":{"type":"stack","children":[block("gone"),{"type":"block","content":{"mod":"notes"}}]}},
                {"id":"unknown","root":{"type":"column","children":[block("gone"),{"type":"future"}]}},
                {"id":"empty","root":{"type":"row","children":[]}}
            ]},
            {"id":"other","folder":"/project","tabs":[]}
        ]});
        let after = before.clone();
        before["spaces"][1]["tabs"] = json!([
            {"id":"old","root":{"type":"row","children":[block("exited"),block("gone")]}},
            {"id":"removed","root":block("missing")}
        ]);
        let mut core = Rpc([
            read_reply(7, &before),
            (
                "terminal.get",
                json!({"terminal":"missing"}),
                Err(io::ErrorKind::NotFound.into()),
            ),
            (
                "doc.set",
                json!({"name":DOCUMENT,"version":7,"value":after}),
                Ok(json!({"version":8})),
            ),
            read_reply(8, &after),
        ]
        .into());
        let subscription = json!({"terminals":[
            {"address":"live","state":"live","pid":7},
            {"address":"recovering","state":"live","reason":"signaled"},
            {"address":"gone","state":"finished","reason":"killed"},
            {"address":"exited","state":"finished","reason":"exited"}
        ]});
        let (mut model, mut version) = bootstrap(&mut core, &subscription).unwrap();
        assert_eq!(model.records.len(), 2);
        assert_eq!(model.focused(), model.id("live"));
        assert!(model.id("recovering").is_some());
        // No second terminal.get for the dead split member, and no second write.
        assert!(refresh(&mut core, &mut model, &mut version).unwrap());
        assert_eq!(model.ended, HashSet::from(["gone".into()]));
        assert!(core.0.is_empty());
    }

    #[test]
    fn cleanup_conflict_rechecks_the_tab_instead_of_deleting_an_added_pane() {
        let mut value = json!({"spaces":[{"id":"s","tabs":[
            {"id":"old","root":{"type":"row","children":[block("old")]}}
        ]}]});
        let original = value.clone();
        value["spaces"][0]["tabs"][0]["root"]["children"] = json!([block("old"), block("new")]);
        let mut core = Rpc([
            (
                "doc.set",
                json!({"name":DOCUMENT,"version":1,"value":{"spaces":[{"id":"s","tabs":[]}]}}),
                Err(io::ErrorKind::WouldBlock.into()),
            ),
            read_reply(2, &value),
        ]
        .into());
        cleanup(&mut core, (1, original), &HashSet::from(["old".into()]));
        assert!(core.0.is_empty());
    }

    #[test]
    fn uncertain_terminal_lookup_never_cleans_the_layout() {
        let doc = json!({"spaces":[{"id":"s","tabs":[{"id":"tab","root":block("t1")}]}]});
        let mut core = Rpc([
            read_reply(1, &doc),
            (
                "terminal.get",
                json!({"terminal":"t1"}),
                Err(io::ErrorKind::TimedOut.into()),
            ),
        ]
        .into());
        assert!(bootstrap(&mut core, &json!({"terminals":[]})).is_err());
        assert!(core.0.is_empty());
    }
}
