//! Turns saved tabs and panes into live ones.

use std::collections::HashSet;

use serde_json::Value;

use super::super::pane::{
    normalized_ratios, normalized_sizes, ratios_equivalent, AgentSessionRef, SplitDir,
};
use super::super::{PaneId, PaneNode, Tab, TabKind, TerminalTab, Workspace};
use super::save::{split_key, visit_leaves};
use super::{
    extras_of, f64_vec, invalid, object, opt_string, req_string, HydrateTab, PersistenceError,
};

pub(super) fn id_key(id: u32) -> String {
    id.to_string()
}

pub(super) fn hydrate_disk_tab(
    workspace: &mut Workspace,
    value: Value,
    seen_panes: &mut HashSet<String>,
    seen_tabs: &mut HashSet<u64>,
    tabs: &mut Vec<Tab>,
    unknown_tabs: &mut Vec<Value>,
) -> Result<(), PersistenceError> {
    let map = match value.as_object() {
        Some(map) => map.clone(),
        None => {
            unknown_tabs.push(value);
            return Ok(());
        }
    };
    let Some(Value::String(kind)) = map.get("kind") else {
        unknown_tabs.push(value);
        return Ok(());
    };
    match kind.as_str() {
        "ai-diff" | "git-diff" | "git-history" | "git-commit-file" => {
            // These kinds never hydrate into the live model (React marks
            // them `local:true` and skips them); keep them opaque so a
            // round trip through this build does not destroy them.
            unknown_tabs.push(value);
            return Ok(());
        }
        _ => {}
    }
    if map.get("local") == Some(&Value::Bool(true)) {
        return Err(invalid(
            "persisted private tab found; refusing to load or rewrite it",
        ));
    }
    let disk: HydrateTab = match serde_json::from_value(value.clone()) {
        Ok(disk) => disk,
        Err(_) => {
            unknown_tabs.push(value);
            return Ok(());
        }
    };
    // Tab extras (outside the typed fields) survive keyed by runtime id.
    // The runtime tab id is allocated after pane ids (below) so restored
    // ids increase in document order: leaves, splits, then tabs.
    let tab_extras = extras_of(
        &map,
        &[
            "kind",
            "tree",
            "blocks",
            "customTitle",
            "shell",
            "path",
            "url",
            "preview",
            "id",
            "local",
            "private",
        ],
    );
    let deferred_extras = if tab_extras.is_empty() {
        None
    } else {
        Some(tab_extras)
    };
    if let Some(id_value) = map.get("id") {
        let numeric = id_value.as_u64();
        match numeric {
            Some(n) if n > 0 => {
                if !seen_tabs.insert(n) {
                    return Err(invalid("duplicate persisted tab id"));
                }
            }
            _ => return Err(invalid("persisted tab id must be a positive integer")),
        }
    }

    match disk {
        HydrateTab::Terminal(terminal) => {
            let mut sessions: Vec<Option<AgentSessionRef>> = Vec::new();
            let mut active_leaf: Option<u32> = None;
            if terminal.tree.is_null() {
                unknown_tabs.push(value);
                return Ok(());
            }
            let tree = hydrate_pane(
                workspace,
                &terminal.tree,
                &mut active_leaf,
                seen_panes,
                &mut sessions,
            )?;
            let mut first_leaf: Option<u32> = None;
            let mut first_cwd: Option<String> = None;
            let mut marked_cwd: Option<String> = None;
            visit_leaves(&tree, &mut |id, cwd| {
                if first_leaf.is_none() {
                    first_leaf = Some(id);
                    first_cwd = cwd.map(str::to_owned);
                }
                if active_leaf == Some(id) {
                    marked_cwd = cwd.map(str::to_owned);
                }
            });
            let active_leaf_id = active_leaf
                .or(first_leaf)
                .expect("hydrated pane has a leaf");
            let cwd = marked_cwd.or(first_cwd);
            let title = terminal.custom_title.clone().unwrap_or_else(|| {
                if terminal.private {
                    return "private".to_owned();
                }
                match cwd.as_deref().filter(|c| !c.is_empty()) {
                    Some(c) => super::super::basename(c).to_owned(),
                    None if terminal.blocks => "blocks".to_owned(),
                    None => "shell".to_owned(),
                }
            });
            let tab_id = workspace.alloc_tab_id()?;
            if let Some(extras) = deferred_extras {
                workspace.retained.tab_extras.insert(tab_id, extras);
            }
            workspace
                .retained
                .shell_by_tab
                .insert(id_key(tab_id), terminal.shell.unwrap_or_default());
            let _ = sessions;
            tabs.push(Tab {
                id: tab_id,
                title,
                cold: true,
                kind: TabKind::Terminal(TerminalTab {
                    tree,
                    active_leaf_id,
                    blocks: terminal.blocks,
                    private: terminal.private,
                    custom_title: terminal.custom_title,
                    cwd,
                    shell: None,
                }),
            });
        }
        HydrateTab::Editor { path } => {
            let preview = map.get("preview") == Some(&Value::Bool(true));
            let tab_id = workspace.alloc_tab_id()?;
            if let Some(extras) = deferred_extras {
                workspace.retained.tab_extras.insert(tab_id, extras);
            }
            tabs.push(Tab {
                id: tab_id,
                title: super::super::basename(&path).to_owned(),
                cold: true,
                kind: TabKind::Editor {
                    path,
                    dirty: false,
                    preview,
                    override_language: None,
                },
            });
        }
        HydrateTab::Preview { url } => {
            let tab_id = workspace.alloc_tab_id()?;
            if let Some(extras) = deferred_extras {
                workspace.retained.tab_extras.insert(tab_id, extras);
            }
            tabs.push(Tab {
                id: tab_id,
                title: super::super::title_from_url(&url),
                cold: true,
                kind: TabKind::Preview { url },
            });
        }
        HydrateTab::Markdown { path } => {
            let tab_id = workspace.alloc_tab_id()?;
            if let Some(extras) = deferred_extras {
                workspace.retained.tab_extras.insert(tab_id, extras);
            }
            tabs.push(Tab {
                id: tab_id,
                title: super::super::basename(&path).to_owned(),
                cold: true,
                kind: TabKind::Markdown {
                    path,
                    override_language: None,
                },
            });
        }
    }
    Ok(())
}

fn hydrate_pane(
    workspace: &mut Workspace,
    value: &Value,
    active_leaf: &mut Option<u32>,
    seen_panes: &mut HashSet<String>,
    sessions: &mut Vec<Option<AgentSessionRef>>,
) -> Result<PaneNode, PersistenceError> {
    let map = object(value)?;
    let kind = req_string(map, "kind")?;
    match kind.as_str() {
        "leaf" => {
            let id = workspace.alloc_leaf_id()?;
            let cwd = opt_string(map, "cwd")?;
            let active = map.get("active") == Some(&Value::Bool(true));
            if active && active_leaf.is_none() {
                *active_leaf = Some(id);
            }
            let session = match map.get("session") {
                None | Some(Value::Null) => None,
                Some(session_value) => {
                    let s = object(session_value)?;
                    Some(AgentSessionRef {
                        agent: req_string(s, "agent")?,
                        session_id: req_string(s, "sessionId")?,
                    })
                }
            };
            sessions.push(session.clone());

            // Durable pane id: keep a stored one (validating uniqueness),
            // allocate exactly once for a missing one.
            let pane_id = match map.get("paneId") {
                None | Some(Value::Null) => {
                    let allocated = workspace.alloc_pane_id()?;
                    seen_panes.insert(allocated.as_str().to_owned());
                    Some(allocated)
                }
                Some(Value::String(text)) if !text.is_empty() => {
                    if !seen_panes.insert(text.clone()) {
                        return Err(invalid(format!("duplicate paneId \"{text}\"")));
                    }
                    workspace.note_pane_id(text);
                    PaneId::new(text.clone()).ok()
                }
                Some(_) => return Err(invalid("\"paneId\" must be a nonempty string")),
            };

            let host_id =
                opt_string(map, "hostId")?.and_then(|h| super::super::HostId::new(h).ok());
            let session_id =
                opt_string(map, "sessionId")?.and_then(|h| super::super::SessionId::new(h).ok());
            let pty_instance = opt_string(map, "ptyInstance")?
                .and_then(|h| super::super::PtyInstanceId::new(h).ok());
            let pty_id = match map.get("ptyId") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| invalid("\"ptyId\" must be a u32"))?,
                ),
            };

            let extras = extras_of(
                map,
                &[
                    "kind",
                    "cwd",
                    "active",
                    "paneId",
                    "session",
                    "hostId",
                    "sessionId",
                    "ptyInstance",
                    "ptyId",
                ],
            );
            if !extras.is_empty() {
                if let Some(pane) = &pane_id {
                    workspace
                        .retained
                        .leaf_extras
                        .insert(pane.as_str().to_owned(), extras);
                }
            }
            Ok(PaneNode::Leaf {
                id,
                slot_id: None,
                cwd,
                pane_id,
                session,
                host_id,
                session_id,
                pty_instance,
                pty_id,
            })
        }
        "split" => {
            let dir = match req_string(map, "dir")?.as_str() {
                "row" => SplitDir::Row,
                "col" => SplitDir::Col,
                _ => return Err(invalid("\"dir\" must be \"row\" or \"col\"")),
            };
            let children_values = match map.get("children") {
                Some(Value::Array(values)) => values.clone(),
                _ => return Err(invalid("\"children\" must be an array")),
            };
            let mut children = Vec::new();
            for child in &children_values {
                children.push(hydrate_pane(
                    workspace,
                    child,
                    active_leaf,
                    seen_panes,
                    sessions,
                )?);
            }
            match children.len() {
                0 => {
                    let id = workspace.alloc_leaf_id()?;
                    let pane_id = workspace.alloc_pane_id()?;
                    seen_panes.insert(pane_id.as_str().to_owned());
                    sessions.push(None);
                    Ok(PaneNode::Leaf {
                        id,
                        slot_id: None,
                        cwd: None,
                        pane_id: Some(pane_id),
                        session: None,
                        host_id: None,
                        session_id: None,
                        pty_instance: None,
                        pty_id: None,
                    })
                }
                1 => Ok(children.remove(0)),
                count => {
                    let split_id = workspace.alloc_leaf_id()?;
                    let ratios_value = f64_vec(map, "ratios")?;
                    let sizes_value = f64_vec(map, "sizes")?;
                    let ratios = if !ratios_value.is_empty() {
                        if ratios_value.len() != count {
                            return Err(invalid(
                                "\"ratios\" must be positive and match \"children\"",
                            ));
                        }
                        normalized_ratios(&ratios_value, count)
                            .unwrap_or_else(|| super::super::pane::equal_ratios(count))
                    } else if !sizes_value.is_empty() {
                        normalized_sizes(&sizes_value, count)
                            .map(|sizes| sizes.into_iter().map(|s| s / 100.0).collect::<Vec<_>>())
                            .unwrap_or_else(|| super::super::pane::equal_ratios(count))
                    } else {
                        super::super::pane::equal_ratios(count)
                    };
                    let sizes = if !sizes_value.is_empty()
                        && (ratios_equivalent(&ratios_value, &ratios) || ratios_value.is_empty())
                    {
                        normalized_sizes(&sizes_value, count)
                    } else {
                        None
                    };
                    let node = PaneNode::Split {
                        id: split_id,
                        dir,
                        children,
                        ratios,
                        sizes: sizes.unwrap_or_default(),
                    };
                    let extras = extras_of(map, &["kind", "dir", "children", "ratios", "sizes"]);
                    if !extras.is_empty() {
                        let key = split_key(&node);
                        workspace.retained.split_extras.insert(key, extras);
                    }
                    Ok(node)
                }
            }
        }
        _ => Err(invalid(format!("unknown pane kind \"{kind}\""))),
    }
}
