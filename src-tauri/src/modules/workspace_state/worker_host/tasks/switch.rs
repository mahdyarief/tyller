//! The worker switches that the owner asked for in the chat, beside the runs of
//! their Space. Each step is on disk before its effect, so a restart or a repeated
//! call goes on instead of stopping twice or starting a second writer.

use super::*;
use crate::modules::pty::worker::Ended;

/// Without output for this long the Coordinator hears that nothing proves a safe
/// point. Silence itself never counts as one: a build can be quiet for longer.
pub(in super::super) const QUIET_MS: u64 = 120_000;
/// How soon a worker without a sign of rest is looked at again.
const AGAIN_MS: u64 = 30_000;
/// How soon a process that was told to stop is looked at again.
const LOOK_MS: u64 = 1_000;
/// Closed switches a repeated call can still meet.
const MAX_CLOSED: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in super::super) enum Phase {
    /// The old worker goes on until it is at a safe point.
    Waiting,
    /// It was told to stop. Only the end of its process leads on.
    Stopping,
    /// Its process is gone and the replacement may start.
    Starting,
    Done,
    Failed,
}

/// The worker to replace, as far as it must be known after a restart.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in super::super) struct Old {
    pub run: String,
    pub name: String,
    /// Its process, then those of the parts that stop with it.
    pub pids: Vec<u32>,
    /// The durable id of its pane, which an agent can be resumed in.
    pub pane: Option<String>,
    pub report: Option<String>,
    /// It was told to stop, so only a missing process makes room.
    pub stopped: bool,
    /// That was before it said that its work was over.
    pub interrupted: bool,
}

impl Old {
    /// Only a missing process group proves it. Switches exist only on Unix.
    pub fn gone(&self) -> bool {
        self.pids.iter().all(|pid| Ended::earlier(*pid).now())
    }

    fn lingers(&self) -> bool {
        self.stopped && !self.gone()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in super::super) struct Switch {
    pub id: String,
    pub digest: String,
    pub task: u32,
    /// The activation of the chat's Coordinator that asked.
    pub activation: u64,
    /// The start it asked for, without `switch`.
    pub args: Value,
    /// The owner said not to wait for a safe point.
    pub now: bool,
    pub old: Old,
    pub phase: Phase,
    /// When this phase began.
    pub since: u64,
    /// The Coordinator was told that nothing proves a safe point.
    #[serde(default)]
    pub told: bool,
    #[serde(default)]
    pub starts: u32,
    /// A start was begun. Without its answer nobody knows whether it happened.
    #[serde(default)]
    pub starting: bool,
    /// Not before this time, after a start that can be tried again.
    #[serde(default)]
    pub again: u64,
    #[serde(default)]
    pub new_run: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
}

impl Switch {
    pub fn active(&self) -> bool {
        !matches!(self.phase, Phase::Done | Phase::Failed)
    }

    /// The key of its current start, also in the book of delegated workers.
    pub fn request(&self) -> String {
        format!("switch/{}/{}", self.id, self.starts)
    }

    pub fn enter(&mut self, phase: Phase, now: u64) {
        self.phase = phase;
        self.since = now;
    }
}

#[derive(Default)]
struct Space {
    path: PathBuf,
    list: Vec<Switch>,
    /// The file is there but nobody can read it, so no old worker is known.
    unreadable: bool,
}

#[derive(Default)]
pub(in super::super) struct Switches(HashMap<String, Space>);

pub(in super::super) fn switches_path(runs: &Path) -> PathBuf {
    runs.with_extension("switches.json")
}

impl Switches {
    pub(super) fn ensure(&mut self, space: &str, runs: &Path, now: u64) {
        let path = switches_path(runs);
        if self.0.get(space).is_some_and(|known| known.path == path) {
            return;
        }
        let read = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice::<Vec<Switch>>(&bytes).map_err(|_| ()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(_) => Err(()),
        };
        let unreadable = read.is_err();
        if unreadable {
            log::warn!("workers: the switches of space={space} cannot be read");
        }
        let mut list = read.unwrap_or_default();
        // An old process gets its time to end again after a restart.
        for switch in list.iter_mut().filter(|s| s.active()) {
            switch.since = now;
        }
        let known = Space {
            path,
            list,
            unreadable,
        };
        self.0.insert(space.to_owned(), known);
    }

    pub(super) fn forget(&mut self, space: &str) {
        self.0.remove(space);
    }

    pub fn list(&self, space: &str) -> &[Switch] {
        self.0.get(space).map_or(&[], |known| &known.list)
    }

    pub fn active(&self, space: &str, task: u32) -> Option<&Switch> {
        let mut list = self.list(space).iter();
        list.find(|s| s.task == task && s.active())
    }

    /// The Spaces in which a switch goes on.
    pub fn waiting(&self) -> Vec<String> {
        let open = |known: &Space| known.list.iter().any(Switch::active);
        let spaces = self.0.iter().filter(|(_, known)| open(known));
        spaces.map(|(id, _)| id.clone()).collect()
    }

    /// When one has to be looked at again without any other change.
    pub fn due(&self, now: u64) -> Option<u64> {
        let open = self.0.values().flat_map(|known| &known.list);
        let due = open.filter_map(|s| match s.phase {
            Phase::Stopping => Some(now + LOOK_MS),
            Phase::Starting => Some(s.again).filter(|at| *at > now),
            Phase::Waiting if !s.told => Some((s.since + QUIET_MS).max(now + AGAIN_MS)),
            _ => None,
        });
        due.min()
    }

    /// Whether the end of this worker's turn can let a switch go on.
    pub fn waits_for(&self, space: &str, run: &str) -> bool {
        let mut list = self.list(space).iter();
        list.any(|s| s.phase == Phase::Waiting && s.old.run == run)
    }

    /// A worker of this task was told to stop and its process is still there.
    pub fn blocks(&self, space: &str, task: u32) -> bool {
        let mut list = self.list(space).iter();
        list.any(|s| s.task == task && s.old.lingers())
    }

    pub fn check(&self, space: &str, task: u32) -> Result<(), String> {
        let blocked = self.blocks(space, task);
        (!blocked)
            .then_some(())
            .ok_or_else(|| "worker_still_running".into())
    }

    /// Changes the list on disk first. When that fails nothing changed.
    pub fn edit(
        &mut self,
        space: &str,
        change: impl FnOnce(&mut Vec<Switch>),
    ) -> Result<(), String> {
        const UNSAVED: &str = "unavailable: Tyller cannot save the switch, so nothing was done";
        let known = self.0.get_mut(space).ok_or(UNSAVED)?;
        if known.unreadable {
            return Err(UNSAVED.into());
        }
        let mut list = known.list.clone();
        change(&mut list);
        let over = |s: &Switch| !s.active() && !s.old.lingers();
        let mut closed = list.iter().filter(|s| over(s)).count();
        list.retain(|s| {
            let drop = closed > MAX_CLOSED && over(s);
            closed -= usize::from(drop);
            !drop
        });
        let bytes = serde_json::to_vec(&list).map_err(|_| UNSAVED)?;
        crate::modules::fs::file::write_atomic(&known.path, &bytes).map_err(|e| {
            log::warn!("workers: a switch was not saved: {e}");
            UNSAVED
        })?;
        known.list = list;
        Ok(())
    }

    pub fn put(&mut self, space: &str, switch: Switch) -> Result<(), String> {
        self.edit(space, |list| {
            match list.iter_mut().find(|s| s.id == switch.id) {
                Some(old) => *old = switch,
                None => list.push(switch),
            }
        })
    }
}

impl Tasks {
    /// A run lost in a restart is "unknown" until its process is proven gone.
    pub(in super::super) fn proved_end(&mut self, space: &str, run: &str) {
        let list = self.finished.get_mut(space).into_iter().flatten();
        for task in list.filter(|t| t.task_id == run && t.state == "unknown") {
            task.state = "stopped".into();
            self.dirty.insert(space.to_owned());
        }
    }
}
