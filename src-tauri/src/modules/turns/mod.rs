//! Turn marks as the app runs: agents begin and end turns, and each time the
//! folder they work in is kept as it is. Only in repositories where the person
//! switched it on; everywhere else a turn costs one look for a small file.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use specta::Type;
use tauri::{AppHandle, Manager};
use tyller_state::agents::reducer::{Agent, Provenance};

use super::git::turn_marks::{self, Book, Freeze, GaveUp, Snap, Turn, LIMITS};
use super::git::utils::display_path;
use super::git::{head_commit_opt, lock_for_repo, open_worktree};
use super::workspace::{WorkspaceEnv, WorkspaceRegistry};
use tracker::{Doing, Edge, Tracker};

pub mod commands;
mod tracker;

const SLOW: Duration = Duration::from_secs(4);
const MAX_SLOW: u32 = 2;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct TurnView {
    pub id: u64,
    pub agent: String,
    /// The pane it ran in. After a restart another agent may be there.
    pub pane: Option<u32>,
    pub started_at: u64,
    pub ended_at: Option<u64>,
    pub running: bool,
    /// Its end was not kept, so its changes run on until now.
    pub open_ended: bool,
    pub files: u32,
    /// Other agents with a turn in this folder at the same time.
    pub others: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct FolderTurns {
    /// Turns are being kept here.
    pub following: bool,
    /// The person switched them off here. Otherwise the panel starts them.
    pub off: bool,
    /// Oldest first.
    pub turns: Vec<TurnView>,
    /// Why the last turn could not be kept.
    pub gave_up: Option<GaveUp>,
    /// The last undo, which can itself be undone.
    pub last_undo: Option<LastUndo>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
pub struct LastUndo {
    pub id: u64,
    pub at: u64,
    pub files: u32,
}

/// Where an agent is. Its own word for the folder wins over the pane's.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Place {
    pane: Option<u32>,
    cwd: Option<String>,
}

#[derive(Clone)]
struct Present {
    agent: String,
    place: Place,
    /// Its hooks say when it works.
    reports: bool,
}

struct Active {
    root: String,
    turn: u64,
}

#[derive(Default)]
struct Folder {
    gave_up: Option<GaveUp>,
    slow: u32,
    swept: bool,
}

struct Happened {
    pty: u32,
    agent: String,
    edge: Edge,
    at: u64,
}

#[derive(Default)]
struct Inner {
    tracker: Tracker,
    /// The agent in every terminal that has one.
    agents: BTreeMap<u32, Present>,
    waiting: BTreeMap<Place, Vec<Happened>>,
    busy: BTreeSet<Place>,
    /// Where the turn of every working agent began.
    places: BTreeMap<u32, Place>,
    active: BTreeMap<u32, Active>,
    folders: BTreeMap<String, Folder>,
}

#[derive(Default)]
pub struct Turns {
    inner: Mutex<Inner>,
    quiet: Condvar,
}

/// The agents in one folder.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Here {
    pub working: Vec<String>,
    /// Without hooks nobody knows whether these work.
    pub unseen: Vec<String>,
}

fn views(book: &Book, active: &BTreeSet<u64>) -> Vec<TurnView> {
    let end = |t: &Turn| match t.ended_at {
        Some(at) => at,
        None if active.contains(&t.id) => u64::MAX,
        None => t.started_at,
    };
    book.turns
        .iter()
        .map(|turn| {
            let others: BTreeSet<&String> = book
                .turns
                .iter()
                .filter(|o| o.id != turn.id && o.started_at < end(turn) && turn.started_at < end(o))
                .map(|o| &o.agent)
                .collect();
            let running = active.contains(&turn.id);
            TurnView {
                id: turn.id,
                agent: turn.agent.clone(),
                pane: turn.pane,
                started_at: turn.started_at,
                ended_at: turn.ended_at,
                running,
                open_ended: !running && turn.end.is_none(),
                files: turn.files,
                others: others.into_iter().cloned().collect(),
            }
        })
        .collect()
}

impl Inner {
    fn see(&mut self, pty: u32, agent: Option<&Agent>) -> Vec<(Edge, Place)> {
        let edges = match agent {
            Some(agent) => {
                let reports = agent.provenance == Provenance::Hook;
                let place = Place {
                    pane: agent.pane_id,
                    cwd: agent.cwd.clone(),
                };
                self.agents.insert(
                    pty,
                    Present {
                        agent: agent.agent.clone(),
                        place,
                        reports,
                    },
                );
                if reports {
                    self.tracker.see(pty, Doing::of(agent), agent.turn)
                } else {
                    self.tracker.gone(pty).into_iter().collect()
                }
            }
            None => {
                self.agents.remove(&pty);
                self.tracker.gone(pty).into_iter().collect()
            }
        };
        edges
            .into_iter()
            .filter_map(|edge| {
                // The end of a turn goes where its beginning went, even when
                // the agent moved on.
                let place = match edge {
                    Edge::Began => {
                        let place = self.agents.get(&pty)?.place.clone();
                        self.places.insert(pty, place.clone());
                        place
                    }
                    Edge::Ended => self.places.remove(&pty)?,
                };
                Some((edge, place))
            })
            .collect()
    }
}

impl Turns {
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// What the agent in a terminal was last seen as, or that there is none.
    /// Never waits for Git.
    pub fn pane(&self, app: &AppHandle, pty: u32, agent: Option<&Agent>) {
        let mut inner = self.lock();
        for (edge, place) in inner.see(pty, agent) {
            inner
                .waiting
                .entry(place.clone())
                .or_default()
                .push(Happened {
                    pty,
                    agent: agent.map(|a| a.agent.clone()).unwrap_or_default(),
                    edge,
                    at: turn_marks::now_ms(),
                });
            if inner.busy.insert(place.clone()) {
                let app = app.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    app.state::<Turns>().drain(&app, &place);
                });
            }
        }
    }

    fn drain(&self, app: &AppHandle, place: &Place) {
        loop {
            let happened = {
                let mut inner = self.lock();
                match inner.waiting.remove(place) {
                    Some(happened) => happened,
                    None => {
                        inner.busy.remove(place);
                        self.quiet.notify_all();
                        return;
                    }
                }
            };
            match folder_of(app, place) {
                Some(cwd) => self.write_down(&app.state(), &cwd, place.pane, happened),
                None => self.forget_active(&happened),
            }
        }
    }

    /// Waits until everything that happened so far is written down.
    pub fn settle(&self, at_most: Duration) {
        let _ = self
            .quiet
            .wait_timeout_while(self.lock(), at_most, |inner| !inner.busy.is_empty());
    }

    fn forget_active(&self, happened: &[Happened]) {
        let mut inner = self.lock();
        for each in happened {
            inner.active.remove(&each.pty);
        }
    }

    /// One snapshot answers for everything that happened up to now.
    fn write_down(
        &self,
        registry: &WorkspaceRegistry,
        cwd: &str,
        pane: Option<u32>,
        happened: Vec<Happened>,
    ) {
        if !turn_marks::followed(Path::new(cwd)) {
            return self.forget_active(&happened);
        }
        // Not a folder of a project that is open in Tyller.
        let Ok(repo) = open_worktree(registry, cwd, &WorkspaceEnv::Local) else {
            return self.forget_active(&happened);
        };
        let root = display_path(&repo.local_path);
        // An undo in progress must not be kept half done.
        let lock = lock_for_repo(&repo);
        let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let (tired, sweep) = {
            let mut inner = self.lock();
            let folder = inner.folders.entry(root.clone()).or_default();
            let sweep = !std::mem::replace(&mut folder.swept, true);
            (folder.slow >= MAX_SLOW, sweep)
        };
        if sweep {
            if let Err(error) = turn_marks::drop_orphans(&repo) {
                log::warn!("could not clean up turn marks: {error}");
            }
        }
        let (snap, gave_up, slow) = if tired {
            (None, Some(GaveUp::Slow), true)
        } else {
            match turn_marks::freeze(&repo, LIMITS) {
                Ok(Freeze::Taken { snap, took }) => (Some(snap), None, took > SLOW),
                Ok(Freeze::GaveUp(reason)) => (None, Some(reason), reason == GaveUp::Slow),
                Err(error) => {
                    log::warn!("could not keep a turn: {error}");
                    (None, None, false)
                }
            }
        };
        let head = head_commit_opt(&repo).ok().flatten();
        for Happened {
            pty,
            agent,
            edge,
            at,
        } in happened
        {
            let written = match edge {
                Edge::Began => {
                    let Some(snap) = &snap else { continue };
                    turn_marks::update(&repo, |book| {
                        let id = book.next_id();
                        book.turns.push(Turn {
                            id,
                            agent: agent.clone(),
                            pane,
                            started_at: at,
                            start: snap.clone(),
                            head: head.clone(),
                            ..Turn::default()
                        });
                        id
                    })
                    .map(|(_, turn)| {
                        let root = root.clone();
                        self.lock().active.insert(pty, Active { root, turn });
                    })
                }
                Edge::Ended => {
                    let Some(Active { turn: id, .. }) = self.lock().active.remove(&pty) else {
                        continue;
                    };
                    let end = snap.as_ref().and_then(|snap| {
                        let book = turn_marks::read(&repo).ok()?;
                        let start = &book.turn(id)?.start;
                        let files = turn_marks::changed_files(&repo, start, snap).ok()?;
                        Some((snap, files))
                    });
                    turn_marks::update(&repo, |book| finish(book, id, at, end)).map(drop)
                }
            };
            if let Err(error) = written {
                log::warn!("could not keep a turn: {error}");
            }
        }
        let mut inner = self.lock();
        let folder = inner.folders.entry(root).or_default();
        folder.gave_up = gave_up;
        folder.slow = if slow { folder.slow + 1 } else { 0 };
    }

    pub fn view(&self, root: &str, book: &Book) -> FolderTurns {
        let inner = self.lock();
        let active = inner.active.values().filter(|a| a.root == root);
        let switch = turn_marks::switch(Path::new(root));
        let last = book.safety.last().filter(|s| !s.after.is_empty());
        FolderTurns {
            following: switch == Some(true),
            off: switch == Some(false),
            turns: views(book, &active.map(|a| a.turn).collect()),
            gave_up: inner.folders.get(root).and_then(|f| f.gave_up),
            last_undo: last.map(|s| LastUndo {
                id: s.id,
                at: s.at,
                files: s.paths.len() as u32,
            }),
        }
    }

    /// After the switch was used at `root`: a folder that was too slow gets
    /// another chance, and turns whose marks are gone are not ended later.
    fn switched(&self, root: &str) {
        let mut inner = self.lock();
        inner.folders.remove(root);
        inner
            .active
            .retain(|_, turn| turn_marks::followed(Path::new(&turn.root)));
    }

    /// The agents that may be changing files under `root` now, whether or not
    /// turns are kept there.
    fn here(
        &self,
        registry: &WorkspaceRegistry,
        root: &str,
        folder: impl Fn(&Place) -> Option<String>,
    ) -> Here {
        let agents: Vec<(Present, bool, Vec<Place>)> = {
            let inner = self.lock();
            let each = inner.agents.iter().map(|(pty, agent)| {
                let mut places = vec![agent.place.clone()];
                places.extend(inner.places.get(pty).cloned());
                places.dedup();
                (agent.clone(), inner.tracker.is_running(*pty), places)
            });
            each.collect()
        };
        let inside = |place: &Place| {
            let Some(cwd) = folder(place) else {
                return false;
            };
            match open_worktree(registry, &cwd, &WorkspaceEnv::Local) {
                Ok(repo) => display_path(&repo.local_path) == root,
                // In a folder above the project.
                Err(_) => Path::new(root).starts_with(&cwd),
            }
        };
        let mut here = Here::default();
        for (Present { agent, reports, .. }, working, places) in agents {
            if (working || !reports) && places.iter().any(inside) {
                if working {
                    &mut here.working
                } else {
                    &mut here.unseen
                }
                .push(agent);
            }
        }
        for names in [&mut here.working, &mut here.unseen] {
            names.sort();
            names.dedup();
        }
        here
    }
}

/// A turn that changed no file is forgotten: there is nothing to look at.
fn finish(book: &mut Book, id: u64, at: u64, end: Option<(&Snap, u32)>) {
    if matches!(end, Some((_, 0))) {
        book.turns.retain(|t| t.id != id);
        return;
    }
    if let Some(turn) = book.turns.iter_mut().find(|t| t.id == id) {
        turn.ended_at = Some(at);
        if let Some((snap, files)) = end {
            turn.end = Some(snap.clone());
            turn.files = files;
        }
    }
}

/// Nothing for a pane on a server: its folder is not one on this computer.
fn folder_of(app: &AppHandle, place: &Place) -> Option<String> {
    let workspace = app.state::<super::workspace_state::WorkspaceService>();
    let shown = workspace.local_pane_folder(place.pane?)?;
    place.cwd.clone().or(shown)
}

#[cfg(test)]
#[path = "tests/turns.rs"]
mod tests;
