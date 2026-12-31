//! Runs the switches of all Spaces from the loop of the worker panel.

use super::*;
use crate::modules::workspace_state::coordinator_bot::{delegation as book, SpaceKey};
use tyller_state::workspace::PaneNode;

/// The durable id of one pane of a tab.
pub(super) fn pane_of(node: &PaneNode, leaf: u32) -> Option<String> {
    match node {
        PaneNode::Leaf { id, pane_id, .. } if *id == leaf => {
            pane_id.as_ref().map(|pane| pane.as_str().to_owned())
        }
        PaneNode::Leaf { .. } => None,
        PaneNode::Split { children, .. } => children.iter().find_map(|c| pane_of(c, leaf)),
    }
}

fn leaf_of(node: &PaneNode, pane: &str) -> Option<u32> {
    match node {
        PaneNode::Leaf { id, pane_id, .. } => (pane_id.as_ref()?.as_str() == pane).then_some(*id),
        PaneNode::Split { children, .. } => children.iter().find_map(|c| leaf_of(c, pane)),
    }
}

/// Without its saved conversation a pane opens as a plain shell.
fn give_up_session(node: &mut PaneNode, pane: &str) -> bool {
    match node {
        PaneNode::Leaf {
            pane_id, session, ..
        } => pane_id.as_ref().is_some_and(|id| id.as_str() == pane) && session.take().is_some(),
        PaneNode::Split { children, .. } => children.iter_mut().any(|c| give_up_session(c, pane)),
    }
}

struct App<'a> {
    app: &'a AppHandle,
    s: &'a mut Session,
    ptys: tauri::State<'a, PtyState>,
    usage: Vec<usage::LeafChange>,
    changed: bool,
}

impl App<'_> {
    /// Else the next start of Tyller resumes the old agent beside the new one.
    fn forget_session(&mut self, host: &Workers, pty: u32) {
        let before = view_bytes(&self.s.model);
        let at = usage::change_time();
        let (model, path) = (&mut self.s.model, &self.s.path);
        let changes = usage::replace_leaf_session(model, path, pty, None, host, at);
        self.usage.extend(changes.unwrap_or_default());
        self.publish(&before);
    }

    /// The same for a pane that has no terminal since the restart.
    fn forget_pane(&mut self, pane: &str) {
        let before = view_bytes(&self.s.model);
        let mut tabs = self
            .s
            .model
            .spaces_mut()
            .iter_mut()
            .flat_map(|s| &mut s.tabs);
        let given = tabs.any(|tab| match &mut tab.kind {
            TabKind::Terminal(terminal) => give_up_session(&mut terminal.tree, pane),
            _ => false,
        });
        if given {
            self.publish(&before);
        }
    }

    fn publish(&mut self, before: &[u8]) {
        let ids: Vec<String> = self
            .s
            .model
            .spaces()
            .iter()
            .map(|s| s.meta.id.clone())
            .collect();
        let stream = self.app.state::<StateStream>();
        // The view does not show a session, so the save cannot wait for a change in it.
        let _ = self.s.commit_publish(&stream, &ids, before);
        self.app.state::<WorkspaceService>().changed(self.s);
    }
}

impl World for App<'_> {
    fn epoch(&self, space: &str) -> Option<u64> {
        let (meta, _) = usage::local_root(&self.s.model, space).ok()?;
        let pref = meta.orchestration.filter(|pref| pref.enabled)?;
        Some(pref.activation_epoch.into())
    }

    fn always(&self, space: &str) -> bool {
        let team = usage::local_root(&self.s.model, space)
            .and_then(|(meta, root)| {
                Ok((team_store::path(&self.s.path, space, &root)?, meta, root))
            })
            .and_then(|(path, meta, root)| Ok((team_store::load(&path)?, meta, root)));
        team.is_ok_and(|(team, meta, root)| {
            let key = SpaceKey {
                id: space.to_owned(),
                root,
            };
            let epoch = meta.orchestration.unwrap_or_default().activation_epoch;
            let team = starts_all(&Owner::Bot(key, epoch.into()), team);
            team.mcp && team.approval_mode() == Approval::Always
        })
    }

    fn look(&self, run: &mut Live) -> u64 {
        run.look(&self.ptys);
        let target = self.ptys.pane_target(run.pane, Some(run.pty));
        target.and_then(|t| t.link.last_output()).unwrap_or(0)
    }

    fn reopened(&self, pane: &str) -> bool {
        let tabs = self.s.model.spaces().iter().flat_map(|s| &s.tabs);
        let mut leaves = tabs.filter_map(|tab| match &tab.kind {
            TabKind::Terminal(terminal) => leaf_of(&terminal.tree, pane),
            _ => None,
        });
        leaves.any(|leaf| self.ptys.pane_has_agent(leaf))
    }

    fn stop(&mut self, host: &mut Workers, run: &str) -> Result<(), String> {
        let live = host.live.get(run).ok_or("not_found")?;
        let (space, pty) = (live.space.clone(), live.pty);
        self.forget_session(host, pty);
        let end = |pty| crate::modules::pty::worker::stop(self.app, &self.ptys, pty);
        host.stop_worker((self.s.stamp.boot_id.as_str(), &space), run, end)?;
        self.changed = true;
        Ok(())
    }

    fn issued(&self, space: &str, switch: &Switch) -> Option<String> {
        let (_, root) = usage::local_root(&self.s.model, space).ok()?;
        let key = SpaceKey {
            id: space.to_owned(),
            root,
        };
        let found = book::issued(&self.s.path, &key, switch.activation, &switch.request());
        found.ok().flatten().map(|(_, run)| run)
    }
}

/// One look at every Space with a switch. The next start comes with its Space.
fn step(app: &AppHandle) -> Result<(Option<(String, Switch)>, bool), String> {
    app.state::<WorkspaceService>().with_session(|s| {
        let registry = app.state::<Mutex<Workers>>();
        let mut host = registry.lock().map_err(|_| "unavailable")?;
        let mut world = App {
            app,
            s,
            ptys: app.state::<PtyState>(),
            usage: Vec::new(),
            changed: false,
        };
        for space in host.tasks.switches.waiting() {
            // Its events need a board, which only the first tool call makes.
            if let (Some(epoch), Ok((_, root))) = (
                world.epoch(&space),
                usage::local_root(&world.s.model, &space),
            ) {
                let id = space.clone();
                host.own_board(&Owner::Bot(SpaceKey { id, root }, epoch));
            }
            let before = json!(host.tasks.switches.list(&space));
            let next = host.step_switches(&space, &mut world, clock());
            world.changed |= before != json!(host.tasks.switches.list(&space));
            let Some(switch) = next else {
                continue;
            };
            if let Some(pane) = &switch.old.pane {
                world.forget_pane(pane);
            }
            usage::record_changes(world.usage);
            return Ok((Some((space, switch)), world.changed));
        }
        usage::record_changes(world.usage);
        Ok((None, world.changed))
    })
}

/// Starts the replacement on the path of every other worker of the chat.
fn start(app: &AppHandle, space: &str, switch: &Switch) -> Result<Value, String> {
    // The first login capture can take seconds: do it before any lock.
    crate::modules::agent_command::find_freebuff_auth(app);
    let mut args = switch.args.clone();
    args["requestId"] = json!(switch.request());
    args["brief"] = json!(take_over(
        &switch.old,
        args["brief"].as_str().unwrap_or_default()
    ));
    let mut pending = None;
    let result = app.state::<WorkspaceService>().with_session(|s| {
        let (_, root) = usage::local_root(&s.model, space)?;
        let key = SpaceKey {
            id: space.to_owned(),
            root,
        };
        let owner = Owner::Bot(key, switch.activation);
        let admission = (None, &mut None, &mut Default::default());
        write::bot_write(s, app, owner, "agent_spawn", &args, admission, &mut pending)
    })?;
    if let Some(start) = &mut pending {
        start.switch = Some(switch.request());
    }
    finish_call(app, "agent_spawn", result, pending)
}

/// Takes the switches on. Never call it with a lock held: a start takes them all.
pub(in super::super::super) fn drive(app: &AppHandle) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let Ok((next, changed)) = step(app) else {
            return;
        };
        if changed {
            panel_topic::sync(app, None);
        }
        let Some((space, switch)) = next else {
            return;
        };
        let result = start(app, &space, &switch);
        if let Ok(mut host) = app.state::<Mutex<Workers>>().lock() {
            host.switch_started(&space, &switch.id, result, clock());
        }
        panel_topic::sync(app, Some(&space));
    }
}

/// After a restart: opens the Spaces whose switches were not over, which looks at them.
pub(in crate::modules::workspace_state) fn resume(app: &AppHandle) {
    let spaces = app.state::<WorkspaceService>().with_session(|s| {
        let saved = |space: &str| {
            let (meta, root) = usage::local_root(&s.model, space).ok()?;
            meta.orchestration.filter(|pref| pref.enabled)?;
            let runs = team_store::tasks_path(&s.path, space, &root).ok()?;
            tasks::switches_path(&runs).is_file().then_some(())
        };
        let ids = s.model.spaces().iter().map(|space| &space.meta.id);
        Ok(ids
            .filter(|id| saved(id).is_some())
            .cloned()
            .collect::<Vec<_>>())
    });
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        for space in spaces.unwrap_or_default() {
            panel_topic::sync(&app, Some(&space));
        }
    });
}
