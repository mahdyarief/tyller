//! Writes the workspace back over the document it came from.

use serde_json::{Map, Value};

use super::super::pane::SplitDir;
use super::super::{PaneNode, Space, SpaceMeta, Tab, TabId, TabKind, Workspace};
use super::hydrate::id_key;
use super::{invalid, PersistenceError, SCHEMA_VERSION};

pub(super) fn split_key(node: &PaneNode) -> String {
    // Keyed by the first leaf's pane id inside the split, stable across a
    // split's own runtime id being reallocated on the next load.
    let first = node.leaf_ids().first().copied();
    match first {
        Some(_) => node
            .pane_id_of_first_leaf()
            .unwrap_or_else(|| "split".to_owned()),
        None => "split".to_owned(),
    }
}

pub(super) fn visit_leaves(node: &PaneNode, visit: &mut impl FnMut(u32, Option<&str>)) {
    match node {
        PaneNode::Leaf { id, cwd, .. } => visit(*id, cwd.as_deref()),
        PaneNode::Split { children, .. } => {
            for child in children {
                visit_leaves(child, visit);
            }
        }
    }
}

fn is_persisted(tab: &Tab) -> bool {
    match &tab.kind {
        // Private tabs persist too, flagged, so their hosted shell reattaches
        // after a restart and the assistant still cannot read it (owner, 2026-12-17).
        TabKind::Terminal(_)
        | TabKind::Editor { dirty: false, .. }
        | TabKind::Preview { .. }
        | TabKind::Markdown { .. } => true,
        _ => false,
    }
}

fn pane_value(
    node: &PaneNode,
    active_leaf_id: u32,
    retained: &super::super::RetainedDocument,
) -> Value {
    match node {
        PaneNode::Leaf {
            cwd,
            pane_id,
            session,
            host_id,
            session_id,
            pty_instance,
            pty_id,
            ..
        } => {
            let mut map = Map::new();
            map.insert("kind".into(), Value::String("leaf".into()));
            let mut extras: Map<String, Value> = Map::new();
            if let Some(pane) = pane_id {
                map.insert("paneId".into(), Value::String(pane.as_str().to_owned()));
                if let Some(stored) = retained.leaf_extras.get(pane.as_str()) {
                    extras = stored.clone();
                }
            }
            map.extend(extras);
            if let Some(cwd) = cwd {
                map.insert("cwd".into(), Value::String(cwd.clone()));
            }
            if let Some(session) = session {
                map.insert(
                    "session".into(),
                    serde_json::json!({
                        "agent": session.agent,
                        "sessionId": session.session_id,
                    }),
                );
            }
            if let Some(host) = host_id {
                map.insert("hostId".into(), Value::String(host.as_str().to_owned()));
            }
            if let Some(session) = session_id {
                map.insert(
                    "sessionId".into(),
                    Value::String(session.as_str().to_owned()),
                );
            }
            if let Some(instance) = pty_instance {
                map.insert(
                    "ptyInstance".into(),
                    Value::String(instance.as_str().to_owned()),
                );
            }
            if let Some(pty) = pty_id {
                map.insert("ptyId".into(), Value::from(*pty));
            }
            let id = match node {
                PaneNode::Leaf { id, .. } => *id,
                _ => 0,
            };
            if id == active_leaf_id {
                map.insert("active".into(), Value::Bool(true));
            }
            Value::Object(map)
        }
        PaneNode::Split {
            dir,
            children,
            ratios,
            sizes,
            ..
        } => {
            let mut map = Map::new();
            map.insert("kind".into(), Value::String("split".into()));
            map.insert(
                "dir".into(),
                Value::String(
                    match dir {
                        SplitDir::Row => "row",
                        SplitDir::Col => "col",
                    }
                    .into(),
                ),
            );
            let key = split_key(node);
            if let Some(extras) = retained.split_extras.get(&key) {
                map.extend(extras.clone());
            }
            map.insert(
                "children".into(),
                Value::Array(
                    children
                        .iter()
                        .map(|child| pane_value(child, active_leaf_id, retained))
                        .collect(),
                ),
            );
            let equal = ratios
                .iter()
                .all(|ratio| *ratio == 1.0 / children.len() as f64);
            if !equal {
                map.insert(
                    "ratios".into(),
                    Value::Array(ratios.iter().map(|r| serde_json::json!(r)).collect()),
                );
            } else if !sizes.is_empty() {
                map.insert(
                    "sizes".into(),
                    Value::Array(sizes.iter().map(|s| serde_json::json!(s)).collect()),
                );
            }
            Value::Object(map)
        }
    }
}

pub(super) fn tab_value(tab: &Tab, workspace: &Workspace) -> Option<Value> {
    if !is_persisted(tab) {
        return None;
    }
    let mut map = Map::new();
    match &tab.kind {
        TabKind::Terminal(terminal) => {
            map.insert("kind".into(), Value::String("terminal".into()));
            if terminal.blocks {
                map.insert("blocks".into(), Value::Bool(true));
            }
            if terminal.private {
                map.insert("private".into(), Value::Bool(true));
            }
            if let Some(title) = &terminal.custom_title {
                map.insert("customTitle".into(), Value::String(title.clone()));
            }
            if let Some(shell) = terminal
                .shell
                .as_ref()
                .or_else(|| workspace.retained.shell_by_tab.get(&id_key(tab.id)))
                .filter(|shell| !shell.is_empty())
            {
                map.insert("shell".into(), Value::String(shell.clone()));
            }
            map.insert(
                "tree".into(),
                pane_value(&terminal.tree, terminal.active_leaf_id, &workspace.retained),
            );
        }
        TabKind::Editor { path, preview, .. } => {
            map.insert("kind".into(), Value::String("editor".into()));
            map.insert("path".into(), Value::String(path.clone()));
            if *preview {
                map.insert("preview".into(), Value::Bool(true));
            }
        }
        TabKind::Preview { url } => {
            map.insert("kind".into(), Value::String("preview".into()));
            map.insert("url".into(), Value::String(url.clone()));
        }
        TabKind::Markdown { path, .. } => {
            map.insert("kind".into(), Value::String("markdown".into()));
            map.insert("path".into(), Value::String(path.clone()));
        }
        _ => return None,
    }
    if let Some(extras) = workspace.retained.tab_extras.get(&tab.id) {
        for (key, value) in extras {
            map.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    Some(Value::Object(map))
}

fn active_disk_tab(workspace: &Workspace, space: &Space) -> Option<(usize, TabId)> {
    let preferred = (workspace.active_id.as_deref() == Some(&space.meta.id))
        .then_some(space.active_tab_id)
        .flatten();
    let tabs = || {
        space
            .tabs
            .iter()
            .filter(|tab| is_persisted(tab))
            .enumerate()
    };
    let find = |id| tabs().find(|(_, tab)| Some(tab.id) == id);
    find(preferred)
        .or_else(|| find(space.persisted_active_tab_id))
        .or_else(|| tabs().next())
        .map(|(index, tab)| (index, tab.id))
}

pub fn active_tab_ids(workspace: &Workspace) -> Vec<(String, Option<TabId>)> {
    workspace
        .spaces
        .iter()
        .map(|space| {
            (
                space.meta.id.clone(),
                active_disk_tab(workspace, space).map(|(_, id)| id),
            )
        })
        .collect()
}

pub fn record_saved_active_tab_ids(workspace: &mut Workspace, tabs: Vec<(String, Option<TabId>)>) {
    for (id, tab) in tabs {
        if let Some(space) = workspace
            .spaces
            .iter_mut()
            .find(|space| space.meta.id == id)
        {
            space.persisted_active_tab_id = tab;
        }
    }
}

pub(super) fn space_value(meta: &SpaceMeta, workspace: &Workspace) -> Value {
    let mut map = Map::new();
    map.insert("id".into(), Value::String(meta.id.clone()));
    map.insert("name".into(), Value::String(meta.name.clone()));
    map.insert(
        "root".into(),
        match &meta.root {
            Some(root) => Value::String(root.clone()),
            None => Value::Null,
        },
    );
    if let Some(raw) = workspace.retained.raw_env.get(&meta.id) {
        map.insert("env".into(), raw.clone());
    } else {
        map.insert(
            "env".into(),
            serde_json::to_value(&meta.env).unwrap_or(Value::Null),
        );
    }
    if let Some(control) = &meta.orchestration {
        map.insert(
            "orchestration".into(),
            serde_json::json!({
                "spaceId": meta.id, "env": meta.env, "control": control
            }),
        );
    }
    if let Some(color) = meta.color {
        map.insert("color".into(), Value::from(color));
    }
    let view = meta.view.as_ref().or(meta.host_window_label.as_ref());
    if let Some(view) = view {
        map.insert("view".into(), Value::String(view.clone()));
        map.insert("hostWindowLabel".into(), Value::String(view.clone()));
    }
    if let Some(return_to) = &meta.return_to {
        map.insert("returnTo".into(), Value::String(return_to.clone()));
    }
    map.insert("createdAt".into(), serde_json::json!(meta.created_at));
    map.insert("updatedAt".into(), serde_json::json!(meta.updated_at));
    if let Some(extras) = workspace.retained.space_extras.get(&meta.id) {
        for (key, value) in extras {
            map.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }
    Value::Object(map)
}

pub fn save_workspace(workspace: &Workspace) -> Result<Vec<u8>, PersistenceError> {
    // A retained unknown variant blocks the save: silently dropping it
    // would destroy data this build does not understand.
    if workspace
        .retained
        .unknown_tabs
        .values()
        .any(|tabs| !tabs.is_empty())
    {
        return Err(invalid(
            "workspace contains a tab kind this build does not understand; refusing to save",
        ));
    }

    let mut store = Map::new();
    store.insert("version".into(), Value::from(SCHEMA_VERSION));
    store.insert("schemaVersion".into(), Value::from(SCHEMA_VERSION));
    store.insert(
        "activeId".into(),
        serde_json::to_value(&workspace.active_id)?,
    );
    if let Some(by_window) = &workspace.retained.active_id_by_window {
        store.insert("activeIdByWindow".into(), by_window.clone());
    }
    store.insert(
        "spaces".into(),
        Value::Array(
            workspace
                .spaces
                .iter()
                .map(|space| space_value(&space.meta, workspace))
                .collect(),
        ),
    );
    for space in &workspace.spaces {
        let tabs: Vec<Value> = space
            .tabs
            .iter()
            .filter_map(|tab| tab_value(tab, workspace))
            .collect();
        let mut state = Map::new();
        state.insert("tabs".into(), Value::Array(tabs));
        state.insert(
            "activeTabIndex".into(),
            Value::from(active_disk_tab(workspace, space).map_or(0, |(index, _)| index)),
        );
        let saved: Vec<TabId> = space
            .tabs
            .iter()
            .filter(|tab| is_persisted(tab))
            .map(|tab| tab.id)
            .collect();
        if let Some(groups) = space.saved_groups(&saved) {
            state.insert("tabGroups".into(), groups);
        }
        if let Some(extras) = workspace.retained.state_extras.get(&space.meta.id) {
            for (key, value) in extras {
                state.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        store.insert(format!("state:{}", space.meta.id), Value::Object(state));
    }
    for (key, value) in &workspace.retained.orphan_states {
        store.entry(key.clone()).or_insert_with(|| value.clone());
    }
    for (key, value) in &workspace.retained.root_unknown {
        store.entry(key.clone()).or_insert_with(|| value.clone());
    }
    Ok(serde_json::to_vec_pretty(&store)?)
}
