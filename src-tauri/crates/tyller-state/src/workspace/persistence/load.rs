//! Reads a saved workspace.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Map, Value};

use super::super::{Space, SpaceMeta, Workspace, WorkspaceEnv};
use super::hydrate::hydrate_disk_tab;
use super::{extras_of, invalid, object, opt_string, req_string, PersistenceError, SCHEMA_VERSION};

fn marker_ok(store: &Map<String, Value>, key: &str) -> Result<bool, PersistenceError> {
    match store.get(key) {
        None => Ok(false),
        Some(value) => match value {
            Value::Number(number) if *number == serde_json::Number::from(SCHEMA_VERSION) => {
                Ok(true)
            }
            other => Err(PersistenceError::UnsupportedVersion(other.clone())),
        },
    }
}

/// Decide whether a loaded document is already canonical Solid form
/// (both markers present and equal to 1). Anything else loads fine but
/// must be backed up before the first converted write.
pub fn needs_migration_bytes(bytes: &[u8]) -> bool {
    let Ok(store) = serde_json::from_slice::<Map<String, Value>>(bytes) else {
        return true;
    };
    if store.is_empty() {
        return false;
    }
    let react = store.get("version").and_then(Value::as_u64);
    let solid = store.get("schemaVersion").and_then(Value::as_u64);
    !(react == Some(SCHEMA_VERSION) && solid == Some(SCHEMA_VERSION))
}

pub fn load_workspace(bytes: &[u8]) -> Result<Workspace, PersistenceError> {
    let mut store: Map<String, Value> = serde_json::from_slice(bytes)?;
    if store.is_empty() {
        return Ok(Workspace::default());
    }
    let react_ok = marker_ok(&store, "version")?;
    let solid_ok = marker_ok(&store, "schemaVersion")?;
    let needs_migration = !(react_ok && solid_ok);

    let spaces_value = store
        .remove("spaces")
        .ok_or_else(|| invalid("missing \"spaces\""))?;
    let spaces_array = spaces_value
        .as_array()
        .ok_or_else(|| invalid("\"spaces\" must be an array"))?;
    if spaces_array.is_empty() && store.contains_key("settings") {
        return Err(invalid(
            "\"spaces\" must not be empty for a non-empty store",
        ));
    }

    // Top-level: everything that is not a known key is retained verbatim.
    let mut root_unknown: BTreeMap<String, Value> = BTreeMap::new();
    let mut active_id_by_window: Option<Value> = None;
    for (key, value) in store.iter() {
        match key.as_str() {
            "spaces" | "activeId" | "version" | "schemaVersion" => {}
            "activeIdByWindow" => active_id_by_window = Some(value.clone()),
            _ if key.starts_with("state:") => {}
            _ => {
                root_unknown.insert(key.clone(), value.clone());
            }
        }
    }
    let saved_active = store.remove("activeId");

    let mut workspace = Workspace::default();
    workspace.retained.needs_migration = needs_migration;
    workspace.retained.original_bytes = Some(bytes.to_vec());
    workspace.retained.root_unknown = root_unknown;
    workspace.retained.active_id_by_window = active_id_by_window;

    let mut seen_panes: HashSet<String> = HashSet::new();
    let mut seen_tabs: HashSet<u64> = HashSet::new();

    for space_value in spaces_array {
        let map = object(space_value)?;
        let id = req_string(map, "id")?;
        if id.is_empty() {
            return Err(invalid("space id must not be empty"));
        }
        if workspace.spaces.iter().any(|s| s.meta.id == id) {
            return Err(invalid(format!("duplicate space id \"{id}\"")));
        }
        let name = req_string(map, "name")?;
        let root = opt_string(map, "root")?;
        let created_at = match map.get("createdAt") {
            None | Some(Value::Null) => 0.0,
            Some(value) => value
                .as_f64()
                .ok_or_else(|| invalid("\"createdAt\" must be a number"))?,
        };
        let updated_at = match map.get("updatedAt") {
            None | Some(Value::Null) => 0.0,
            Some(value) => value
                .as_f64()
                .ok_or_else(|| invalid("\"updatedAt\" must be a number"))?,
        };
        if !created_at.is_finite()
            || created_at < 0.0
            || !updated_at.is_finite()
            || updated_at < 0.0
        {
            return Err(invalid("space timestamps must be nonnegative and finite"));
        }
        let color = match map.get("color") {
            None | Some(Value::Null) => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .and_then(|n| u8::try_from(n).ok())
                    .ok_or_else(|| invalid("\"color\" must be a small integer"))?,
            ),
        };
        let view = opt_string(map, "view")?;
        let host_window_label = opt_string(map, "hostWindowLabel")?;
        if let (Some(view), Some(host)) = (&view, &host_window_label) {
            if view != host {
                return Err(invalid(
                    "\"view\" and \"hostWindowLabel\" disagree; refusing to guess",
                ));
            }
        }
        let view = view.or_else(|| host_window_label.clone());
        let host_window_label = view.clone();

        let return_to = match map.get("returnTo") {
            None | Some(Value::Null) => None,
            Some(Value::String(text)) => Some(text.clone()),
            Some(_) => None,
        };
        let return_to_kept =
            return_to.is_none() && matches!(map.get("returnTo"), Some(value) if !value.is_null());

        // Unknown space fields are retained per space id; a non-object
        // `returnTo` is one of them (kept byte-for-byte, never reinterpreted).
        let mut extras = extras_of(
            map,
            &[
                "id",
                "name",
                "root",
                "env",
                "color",
                "view",
                "hostWindowLabel",
                "returnTo",
                "orchestration",
                "createdAt",
                "updatedAt",
            ],
        );
        if return_to_kept {
            extras.insert("returnTo".into(), map["returnTo"].clone());
        }
        workspace.retained.space_extras.insert(id.clone(), extras);

        // env: absent/null -> local; local, wsl, and SSH parse into their
        // typed form (SSH spaces stay SSH with no live connection —
        // disconnected — and are never treated as local). Anything else
        // is preserved raw and never treated as local.
        let env = match map.get("env") {
            None | Some(Value::Null) => WorkspaceEnv::Local,
            Some(value) => match serde_json::from_value::<WorkspaceEnv>(value.clone()) {
                Ok(env) => env,
                _ => {
                    workspace.retained.raw_env.insert(id.clone(), value.clone());
                    WorkspaceEnv::Local
                }
            },
        };

        // A saved opt-in belongs to one space on one environment. Legacy,
        // malformed, copied and unrecognized environments fail closed.
        let orchestration = map.get("orchestration").and_then(|saved| {
            if workspace.retained.raw_env.contains_key(&id)
                || saved.get("spaceId")?.as_str()? != id
                || saved.get("env")? != &serde_json::to_value(&env).ok()?
            {
                return None;
            }
            let control: super::super::Orchestration =
                serde_json::from_value(saved.get("control")?.clone()).ok()?;
            (control.activation_epoch <= control.revision
                && (control.activation_epoch % 2 == 1) == control.enabled)
                .then_some(control)
        });
        let meta = SpaceMeta {
            orchestration,
            id: id.clone(),
            name,
            root,
            env,
            color,
            view,
            host_window_label,
            return_to,
            created_at,
            updated_at,
        };

        // state:<id>
        let mut state_map: Map<String, Value> = match store.remove(&format!("state:{id}")) {
            Some(Value::Object(map)) => map,
            Some(_) => return Err(invalid(format!("\"state:{id}\" must be an object"))),
            None => Map::new(),
        };
        let state_extras = extras_of(
            &state_map,
            &["tabs", "activeTabIndex", "cards", "tabGroups"],
        );
        if !state_extras.is_empty() {
            workspace
                .retained
                .state_extras
                .insert(id.clone(), state_extras);
        }
        let saved_index = match state_map.remove("activeTabIndex") {
            None | Some(Value::Null) => 0usize,
            Some(value) => value
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| invalid("\"activeTabIndex\" must be a count"))?,
        };
        let tab_values = match state_map.remove("tabs") {
            Some(Value::Array(values)) => values,
            _ => Vec::new(),
        };

        let mut tabs = Vec::new();
        let mut unknown_tabs: Vec<Value> = Vec::new();
        for tab_value in tab_values {
            hydrate_disk_tab(
                &mut workspace,
                tab_value,
                &mut seen_panes,
                &mut seen_tabs,
                &mut tabs,
                &mut unknown_tabs,
            )?;
        }
        if !unknown_tabs.is_empty() {
            workspace
                .retained
                .unknown_tabs
                .insert(id.clone(), unknown_tabs);
        }
        let active_tab_id = tabs
            .get(saved_index)
            .or_else(|| tabs.first())
            .map(|tab| tab.id);
        let mut space = Space {
            meta,
            tabs,
            active_tab_id,
            tab_mru: active_tab_id.into_iter().collect(),
            persisted_active_tab_id: active_tab_id,
            tab_groups: Vec::new(),
            page_tab: None,
        };
        if !state_map
            .get("tabGroups")
            .is_some_and(|saved| space.load_groups(saved))
        {
            if let Some(cards) = state_map.get("cards") {
                space.load_cards(cards);
            }
        }
        workspace.spaces.push(space);
    }

    // Orphan `state:<id>` keys whose space is gone: keep them opaquely.
    for (key, value) in store.iter() {
        if let Some(space_id) = key.strip_prefix("state:") {
            if !workspace.spaces.iter().any(|s| s.meta.id == space_id) {
                workspace
                    .retained
                    .orphan_states
                    .insert(key.clone(), value.clone());
            }
        }
    }

    workspace.active_id = saved_active
        .as_ref()
        .and_then(Value::as_str)
        .filter(|id| workspace.spaces.iter().any(|space| space.meta.id == *id))
        .map(str::to_owned)
        .or_else(|| workspace.spaces.first().map(|space| space.meta.id.clone()));
    workspace.space_mru = workspace.active_id.iter().cloned().collect();
    Ok(workspace)
}
