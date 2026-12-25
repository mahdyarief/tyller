//! The monitor's tab list for Solid: built only from I's access-scoped
//! snapshot inputs and verified live facts. The React process-wide
//! `LoadedSpaces` traversal is unsafe here and must not be restored; I
//! admits spaces per scope before calling `build`.

use std::collections::HashMap;

use serde_json::Value;

/// Verified live facts for one PTY, supplied by I after scope checks.
#[derive(Clone, Debug, Default)]
pub struct LiveFact {
    pub pty_id: u32,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub agent_kind: Option<String>,
    pub agent_state: Option<String>,
}

/// Access-scoped spaces input: only spaces admitted for the caller may be
/// present. Shapes mirror the stored JSON I reads from `WorkspaceService`.
#[derive(Clone, Debug, Default)]
pub struct ScopedSpaces {
    pub spaces: Vec<serde_json::Value>,
    pub states: std::collections::HashMap<String, serde_json::Value>,
}

use super::tabs::{RemoteAgent, RemotePane, RemoteTab, RemoteTabEntry, RemoteWorkspace};

/// Builds every tab of every space in the store. Tabs keep the ids the store
/// holds, so a monitor action names the tab the window already knows.
pub fn build(loaded: &ScopedSpaces, live: &[LiveFact]) -> Vec<RemoteTabEntry> {
    let by_pty: HashMap<u32, &LiveFact> = live.iter().map(|pane| (pane.pty_id, pane)).collect();
    let mut entries = Vec::new();
    for space in &loaded.spaces {
        let Some(space_id) = space.get("id").and_then(Value::as_str) else {
            continue;
        };
        let window = space.get("view").and_then(Value::as_str).unwrap_or("main");
        let space_name = space
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_string);
        let space_color = space
            .get("color")
            .and_then(Value::as_u64)
            .and_then(|color| u8::try_from(color).ok());
        let workspace = workspace_of(space);
        let Some(state) = loaded.states.get(space_id) else {
            continue;
        };
        let Some(tabs) = state.get("tabs").and_then(Value::as_array) else {
            continue;
        };
        for tab in tabs {
            let Some(remote) = tab_of(tab, space_id, &space_name, space_color, &workspace, &by_pty)
            else {
                continue;
            };
            entries.push(RemoteTabEntry {
                window: window.to_string(),
                tab: remote,
            });
        }
    }
    entries.sort_by(|a, b| {
        a.window
            .cmp(&b.window)
            .then(a.tab.space_id.cmp(&b.tab.space_id))
            .then(a.tab.id.cmp(&b.tab.id))
    });
    entries
}

fn workspace_of(space: &Value) -> Option<RemoteWorkspace> {
    let env = space.get("env")?;
    match env.get("kind").and_then(Value::as_str) {
        Some("wsl") => Some(RemoteWorkspace {
            key: format!(
                "wsl:{}",
                env.get("distro").and_then(Value::as_str).unwrap_or("")
            ),
            label: format!(
                "WSL: {}",
                env.get("distro").and_then(Value::as_str).unwrap_or("")
            ),
        }),
        Some("ssh") => Some(RemoteWorkspace {
            key: format!(
                "ssh:{}",
                env.get("host").and_then(Value::as_str).unwrap_or("")
            ),
            label: format!(
                "SSH: {}",
                env.get("host").and_then(Value::as_str).unwrap_or("")
            ),
        }),
        _ => Some(RemoteWorkspace {
            key: "local".into(),
            label: "Local".into(),
        }),
    }
}

fn tab_of(
    tab: &Value,
    space_id: &str,
    space_name: &Option<String>,
    space_color: Option<u8>,
    workspace: &Option<RemoteWorkspace>,
    live: &HashMap<u32, &LiveFact>,
) -> Option<RemoteTab> {
    let id = tab
        .get("id")
        .and_then(Value::as_u64)
        .and_then(|id| u32::try_from(id).ok())?;
    let kind = tab.get("kind").and_then(Value::as_str)?;
    let custom_title = tab.get("customTitle").and_then(Value::as_str);
    if kind != "terminal" {
        let title = custom_title
            .map(str::to_string)
            .or_else(|| tab.get("title").and_then(Value::as_str).map(str::to_string))
            .or_else(|| tab.get("path").and_then(Value::as_str).map(basename))
            .or_else(|| tab.get("url").and_then(Value::as_str).map(str::to_string))
            .unwrap_or_else(|| kind.to_string());
        return Some(RemoteTab {
            id,
            title,
            kind: kind.to_string(),
            space_id: Some(space_id.to_string()),
            workspace: workspace.clone(),
            space_name: space_name.clone(),
            space_color,
            cwd: None,
            mode: None,
            panes: Vec::new(),
            agent: None,
        });
    }

    let mut leaves = Vec::new();
    if let Some(tree) = tab.get("tree") {
        collect_leaves(tree, &mut leaves);
    }
    let mut panes = Vec::with_capacity(leaves.len());
    let mut first_cwd: Option<String> = None;
    let mut agent: Option<(Option<String>, Option<String>)> = None;
    let mut agent_kind: Option<String> = None;
    for (index, leaf) in leaves.iter().enumerate() {
        let saved_pty = leaf
            .get("ptyId")
            .and_then(Value::as_u64)
            .and_then(|id| u32::try_from(id).ok());
        // A shell that has exited is a tab that has exited: the stored id is
        // only a number once no session holds it, and a viewer must not be told
        // it can watch one.
        let facts = saved_pty.and_then(|id| live.get(&id).copied());
        let pty_id = facts.map(|pane| pane.pty_id);
        let cwd = facts
            .and_then(|pane| pane.cwd.clone())
            .or_else(|| leaf.get("cwd").and_then(Value::as_str).map(str::to_string));
        if first_cwd.is_none() {
            first_cwd = cwd.clone();
        }
        if agent.is_none() {
            if let Some(f) = facts {
                if f.agent_state.is_some() {
                    agent_kind = f.agent_kind.clone();
                    agent = Some((f.agent_kind.clone(), f.agent_state.clone()));
                }
            }
        }
        panes.push(RemotePane {
            // The leaf's position in the tab is stable for this layout; the
            // pane a monitor shows is the PTY.
            leaf_id: index as u32 + 1,
            pty_id,
            ended: false,
            active: leaf.get("active").and_then(Value::as_bool).unwrap_or(false),
        });
    }
    let title = custom_title.map(str::to_string).or_else(|| {
        live.iter()
            .filter(|(_, pane)| pane.title.is_some())
            .filter(|(id, _)| panes.iter().any(|pane| pane.pty_id == Some(**id)))
            .map(|(_, pane)| pane.title.clone().unwrap_or_default())
            .next()
    });
    let title = title.unwrap_or_else(|| {
        first_cwd.as_deref().map(basename).unwrap_or_else(|| {
            if tab.get("blocks").is_some() {
                "blocks".into()
            } else {
                "shell".into()
            }
        })
    });
    Some(RemoteTab {
        id,
        title,
        kind: "terminal".into(),
        space_id: Some(space_id.to_string()),
        workspace: workspace.clone(),
        space_name: space_name.clone(),
        space_color,
        cwd: first_cwd,
        mode: Some(if tab.get("blocks").is_some() {
            "blocks".into()
        } else {
            "terminal".into()
        }),
        panes,
        agent: agent.map(|view| RemoteAgent {
            silent: false,
            quiet_since: None,
            kind: agent_kind.or(view.0),
            state: view.1.unwrap_or_else(|| "idle".into()),
            pane: None,
        }),
    })
}

fn collect_leaves<'a>(node: &'a Value, out: &mut Vec<&'a Value>) {
    match node.get("kind").and_then(Value::as_str) {
        Some("leaf") => out.push(node),
        Some("split") => {
            if let Some(children) = node.get("children").and_then(Value::as_array) {
                for child in children {
                    collect_leaves(child, out);
                }
            }
        }
        _ => {}
    }
}

/// The last path segment, for a tab with no title of its own.
fn basename(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(trimmed)
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn loaded() -> ScopedSpaces {
        let spaces = vec![
            json!({
                "id": "s1",
                "name": "alpha",
                "color": 2,
                "env": { "kind": "local" },
                "view": "main",
            }),
            json!({
                "id": "s2",
                "name": "beta",
                "env": { "kind": "wsl", "distro": "Ubuntu" },
                "view": "space-s2",
            }),
        ];
        let mut states = std::collections::HashMap::new();
        states.insert(
            "s1".to_string(),
            json!({
                "activeTabIndex": 0,
                "tabs": [
                    {
                        "id": 7,
                        "kind": "terminal",
                        "tree": {
                            "kind": "split",
                            "dir": "row",
                            "children": [
                                { "kind": "leaf", "cwd": "/tmp/one", "ptyId": 11, "active": true },
                                { "kind": "leaf", "cwd": "/tmp/two", "ptyId": 12 }
                            ]
                        }
                    },
                    { "id": 8, "kind": "editor", "path": "/tmp/one/main.rs" }
                ]
            }),
        );
        // A space no window shows: still listed.
        states.insert(
            "s2".to_string(),
            json!({
                "activeTabIndex": 0,
                "tabs": [
                    { "id": 9, "kind": "terminal", "tree": { "kind": "leaf", "cwd": "/home/me" } }
                ]
            }),
        );
        ScopedSpaces { spaces, states }
    }

    fn live() -> Vec<LiveFact> {
        vec![
            LiveFact {
                pty_id: 11,
                title: Some("vim".into()),
                cwd: Some("/tmp/one/project".into()),
                agent_kind: None,
                agent_state: None,
            },
            LiveFact {
                pty_id: 12,
                title: None,
                cwd: None,
                agent_kind: Some("claude".into()),
                agent_state: Some("attention".into()),
            },
        ]
    }

    #[test]
    fn lists_every_space_with_its_live_facts() {
        let entries = build(&loaded(), &live());
        let ids: Vec<(String, u32)> = entries
            .iter()
            .map(|entry| (entry.window.clone(), entry.tab.id))
            .collect();
        assert_eq!(
            ids,
            vec![
                ("main".into(), 7),
                ("main".into(), 8),
                ("space-s2".into(), 9)
            ]
        );
        let first = &entries[0].tab;
        assert_eq!(first.title, "vim");
        assert_eq!(first.cwd.as_deref(), Some("/tmp/one/project"));
        assert_eq!(first.panes.len(), 2);
        assert_eq!(first.panes[0].pty_id, Some(11));
        assert!(first.panes[0].active);
        assert_eq!(first.workspace.as_ref().unwrap().key, "local");
        assert_eq!(first.space_color, Some(2));
        let agent = first.agent.as_ref().unwrap();
        assert_eq!(agent.kind.as_deref(), Some("claude"));
        assert_eq!(agent.state, "attention");
        assert_eq!(agent.pane, None);
    }

    #[test]
    fn a_space_with_no_window_is_still_listed() {
        let entries = build(&loaded(), &[]);
        let parked = entries
            .iter()
            .find(|entry| entry.tab.id == 9)
            .expect("the parked space's tab is listed");
        assert_eq!(parked.window, "space-s2");
        assert_eq!(parked.tab.space_color, None);
        assert_eq!(parked.tab.cwd.as_deref(), Some("/home/me"));
        assert_eq!(parked.tab.title, "me");
        assert_eq!(parked.tab.workspace.as_ref().unwrap().label, "WSL: Ubuntu");
    }

    #[test]
    fn a_shell_that_exited_leaves_a_tab_with_no_live_pane() {
        let entries = build(&loaded(), &[]);
        let tab = entries.iter().find(|entry| entry.tab.id == 7).unwrap();
        assert!(tab.tab.panes.iter().all(|pane| pane.pty_id.is_none()));
    }

    #[test]
    fn a_non_terminal_tab_is_named_after_its_path() {
        let entries = build(&loaded(), &[]);
        let editor = entries.iter().find(|entry| entry.tab.id == 8).unwrap();
        assert_eq!(editor.tab.title, "main.rs");
        assert!(editor.tab.panes.is_empty());
    }
}
