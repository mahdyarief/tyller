//! One service for native workspace windows and scoped browser documents.
use super::worker_request::{fingerprint, review, Action, Member, Request, Review, ReviewScope};
use super::worker_roles::{Approval, Team};
use super::*;
use crate::modules::pty::worker::TypeBrief;
use crate::modules::{agent_tasks::*, web_remote::WebRemoteState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Component;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TicketState {
    Pending,
    InFlight,
    Failed,
    Partial,
    Committed,
}

struct Ticket {
    space: String,
    /// The window or device that reviews, also after a page reload.
    owner: String,
    batch: ReservedBatch,
    key: String,
    digest: String,
    deadline: u64,
    state: TicketState,
    /// The sessions it was reviewed with. Its own start uses them up, so a
    /// later member or a repeated approval cannot look them up again.
    resumes: Vec<Option<String>>,
    /// The workers whose tabs it was reviewed with.
    seats: Vec<Option<String>>,
    /// Tasks already closed by a person when the review opened; a later close
    /// makes the approval stale.
    task_closed: Vec<u32>,
}

impl Ticket {
    /// Returns `true` for a committed replay; in-flight and partial approvals
    /// fail explicitly instead of replaying as success.
    fn begin_approval(&mut self) -> Result<bool, String> {
        match self.state {
            TicketState::Pending => {
                self.state = TicketState::InFlight;
                Ok(false)
            }
            TicketState::Committed => Ok(true),
            TicketState::InFlight => Err("approval_in_flight".into()),
            TicketState::Failed => Err("launch_failed".into()),
            TicketState::Partial => Err("partial_approval".into()),
        }
    }

    fn abandon_approval(&mut self) {
        if self.state == TicketState::InFlight {
            self.state = TicketState::Pending;
        }
    }

    fn commit_member(&mut self, last: bool) {
        if last {
            self.state = TicketState::Committed;
        }
    }

    fn fail_approval(&mut self, published: usize) {
        // The registry has abandoned the reservation. A new launch must
        // receive a fresh approval even if the first child failed.
        self.state = if published == 0 {
            TicketState::Failed
        } else {
            TicketState::Partial
        };
    }

    /// The approval must name the same request and the same reviewed content:
    /// brief, model, resolved command, team settings, root and session.
    fn check_review(&self, key: &str, digest: &str) -> Result<(), String> {
        if self.key == key && self.digest == digest {
            Ok(())
        } else {
            Err("stale_context".into())
        }
    }

    fn is_pending(&self) -> bool {
        self.state == TicketState::Pending
    }
}
mod allow;
mod continuation;
mod coordinator;
mod delegation;
mod panel_topic;
mod tasks;
pub(crate) use continuation::session_seen;
pub(crate) use delegation::public_agent;
struct Live {
    inbox: mailbox::Mailbox,
    provider: String,
    model: Option<String>,
    title: String,
    started_at: u64,
    updated_at: u64,
    owner_session: String,
    coordinator: Option<u32>,
    role: Option<String>,
    report: Option<String>,
    /// "question", "failed" or "done"; a progress report clears it.
    report_state: Option<String>,
    /// The result file of the latest report, only ever passed on as a path.
    artifact: Option<mailbox::ResultRef>,
    /// The brief of a manual agent until the person has handled it. Tyller
    /// shows it and types it into the terminal only when the agent is automatic.
    paste: Option<String>,
    /// The brief after the person handed it over, to copy it once more until
    /// the first report.
    handed: Option<String>,
    /// Something wakes the panel when the person presses Enter in its tab.
    watched: bool,
    /// What became of typing the brief, shown while the run waits for its paste.
    paste_state: Option<&'static str>,
    task_revision: u32,
    complete: bool,
    talk: continuation::Talk,
    hands: continuation::Hands,
    /// This run continued an earlier worker's conversation.
    continued: bool,

    space: String,
    tab: u32,
    pane: u32,
    pty: u32,
    name: String,
    revision: u64,
    manual: bool,
    hidden: bool,
    /// The command that ran, without the task and environment values.
    ran: String,
    /// A person took this run over; it never counts as the coordinator's own
    /// again, also after it was returned.
    taken_over: bool,
    epoch: u64,
    /// The session allowance that started this run without a click.
    allow_id: Option<u64>,
    /// What the launch decided: it really got the MCP server arguments.
    reach_tools: bool,
    /// Contact before this time does not count (launch or takeover).
    reach_since: u64,
    /// Freebuff was seen in its terminal, also behind another command's name.
    seen_freebuff: bool,
}
impl Live {
    fn is_freebuff(&self) -> bool {
        self.seen_freebuff || tyller_state::settings::starts_freebuff(&self.provider, &self.ran)
    }
    /// A report proves the worker has its task, so the paste is over.
    #[cfg(test)]
    fn set_report(&mut self, message: &str, artifact: Option<mailbox::ResultRef>) {
        self.set_report_state(message, artifact, None);
    }
    fn set_report_state(
        &mut self,
        message: &str,
        artifact: Option<mailbox::ResultRef>,
        state: Option<&str>,
    ) {
        self.report = Some(message.to_owned());
        self.artifact = artifact;
        self.paste = None;
        self.handed = None;
        self.paste_state = None;
        self.report_state = state
            .filter(|s| matches!(*s, "question" | "failed" | "done"))
            .map(str::to_owned);
        self.updated_at = clock();
        self.hands.reported_at = self.updated_at;
    }
    /// It has done its task, still runs and waits for the next one. A worker
    /// that failed, asks something or has a person in its terminal is not free.
    pub(super) fn is_free(&self) -> bool {
        (self.complete || self.report_state.as_deref() == Some("done"))
            && !matches!(self.report_state.as_deref(), Some("question" | "failed"))
            && !self.manual
            && !self.taken_over
            && !self.hidden
            && !self.hands.in_use()
    }
    /// A call from the terminal ends the wait for a person's paste. While
    /// Tyller types, its own result decides.
    fn called(&mut self) {
        if self.paste.is_some() && self.paste_state != Some("typing") {
            self.hand_over();
        }
    }
    fn hand_over(&mut self) {
        if let Some(brief) = self.paste.take() {
            self.handed = Some(brief);
        }
        self.paste_state = None;
        self.updated_at = clock();
    }
    /// The person pressed Enter after the brief was offered, with enough text
    /// before it to be the brief: Freebuff's start screen takes an Enter too.
    /// Text that Tyller pasted itself needs only the Enter.
    fn submitted(&mut self, (at, text): (u64, usize)) {
        let enough = match (&self.paste, self.paste_state) {
            (None, _) | (_, Some("typing")) => false,
            (Some(_), Some("pasted")) => true,
            (Some(brief), _) => text * 2 >= brief.len(),
        };
        if enough && at > self.updated_at {
            self.hand_over();
        }
    }
    /// An answer to a question clears the Needs you reason at once.
    fn answered(&mut self) -> bool {
        if self.report_state.as_deref() == Some("question") {
            self.report_state = None;
            self.updated_at = clock();
            true
        } else {
            false
        }
    }
    /// Whether the agent has reached Tyller; absent for agents that only use
    /// the CLI until their first contact.
    pub(super) fn reach(&self, contacts: &HashMap<u32, u64>, now: u64) -> Option<&'static str> {
        reach_label(
            self.reach_tools,
            self.reach_since,
            contacts.get(&self.pty).copied(),
            None,
            now,
        )
    }
    /// When the first 45 s stop being `waiting`.
    pub(super) fn reach_wake(&self, contacts: &HashMap<u32, u64>, now: u64) -> Option<u64> {
        if !self.reach_tools || self.manual || self.hidden {
            return None;
        }
        if contacts.get(&self.pty).is_some_and(|at| *at >= self.reach_since) {
            return None;
        }
        let at = self.reach_since.saturating_add(REACH_WAIT_MS);
        (at > now).then_some(at)
    }
    /// Applies the result of typing the brief; `Stopped` leaves the text to
    /// the person and only removes the typing mark.
    fn type_result(&mut self, result: TypeBrief) {
        match result {
            TypeBrief::Sent => {
                self.paste = None;
                self.paste_state = None;
            }
            TypeBrief::Stopped => self.paste_state = None,
            other => self.paste_state = other.paste_state(),
        }
        self.updated_at = clock();
    }
    /// Take over when a person last typed and pressed Enter in this terminal.
    fn look(&mut self, state: &PtyState) {
        if let Some(session) = state.session_handle(self.pty) {
            self.hands.typed_at = session.typed_at();
            self.submitted(*session.submitted().borrow());
        }
    }
    /// Follow the bound tab by id; a rename or move never rebinds the run.
    fn follow_tab(&mut self, model: &Workspace, epoch: u64) {
        if let Some(tab) = model
            .spaces()
            .iter()
            .find(|s| s.meta.id == self.space)
            .and_then(|s| s.tabs.iter().find(|t| t.id == self.tab))
        {
            self.name.clone_from(&tab.title);
        }
        self.hidden = terminal_leaf(model, self.tab, self.pane)
            .is_none_or(|(t, m)| t.private || m.id != self.space);
        if epoch != self.epoch || self.hidden {
            self.manual = true;
        }
    }
}
/// Deletes what the data folder keeps for one Space: team, runs, tasks, usage.
pub(super) fn remove_space_files(workspace: &std::path::Path, space: &str, root: &str) {
    let _order = tasks::lock_flush();
    for path in [
        super::team_store::path(workspace, space, root),
        super::team_store::tasks_path(workspace, space, root),
        super::task_list::tasklist_path(workspace, space, root),
        super::usage::ledger_path(workspace, space, root),
    ]
    .into_iter()
    .flatten()
    {
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                log::warn!("could not remove a file of a deleted Space: {e}");
            }
            _ => {}
        }
    }
}

/// Bounded recent coordinator starts; the oldest answer is dropped first.
#[derive(Default)]
pub(crate) struct Starts {
    order: std::collections::VecDeque<String>,
    entries: HashMap<String, (String, u32)>,
}

impl Starts {
    const MAX: usize = 128;
    pub(super) fn get(&self, key: &str) -> Option<&(String, u32)> {
        self.entries.get(key)
    }
    #[cfg(test)]
    pub(super) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(super) fn insert(&mut self, key: String, value: (String, u32)) {
        if !self.entries.contains_key(&key) {
            while self.entries.len() >= Self::MAX {
                let Some(old) = self.order.pop_front() else {
                    break;
                };
                self.entries.remove(&old);
            }
            self.order.push_back(key.clone());
        }
        self.entries.insert(key, value);
    }
}

#[derive(Default)]
pub(crate) struct Workers {
    registry: Registry,
    tasks: tasks::Tasks,
    tasklists: tasks::TaskLists,
    report_seq: u32,
    coordinators: HashMap<String, delegation::Coordinator>,
    /// request key -> (payload fingerprint, tabId) for idempotent starts.
    coordinator_starts: Starts,
    tickets: HashMap<String, Ticket>,
    live: HashMap<String, Live>,
    /// Oldest first; only for follow-ups to a worker that has exited.
    exited: Vec<continuation::Past>,
    panels: HashMap<String, panel_topic::Panel>,
    /// When the panel topic wakes up to drop an expired decision.
    wake: Option<u64>,
    watching: bool,
    allow_seq: u64,
    auto_seq: u64,
    /// Last contact by pty, copied from the control server.
    contacts: HashMap<u32, u64>,
    /// Finished runs that stopped within 10 s without contact.
    finished_reach: HashMap<String, &'static str>,
}

/// How long a started agent may be silent before `missing`, and how early an
/// exit without contact counts as `stopped_early`.
pub(super) const REACH_WAIT_MS: u64 = 45_000;
pub(super) const REACH_EARLY_MS: u64 = 10_000;

/// The reach value for one agent. `connected` needs a contact at or after
/// `since`; `waiting`, `missing` and `stopped_early` only apply when the
/// launch got the tool arguments.
pub(crate) fn reach_label(
    tools: bool,
    since: u64,
    contact: Option<u64>,
    ended_at: Option<u64>,
    now: u64,
) -> Option<&'static str> {
    if contact.is_some_and(|at| at >= since) {
        return Some("connected");
    }
    if !tools {
        return None;
    }
    if let Some(ended) = ended_at {
        return (ended.saturating_sub(since) <= REACH_EARLY_MS).then_some("stopped_early");
    }
    if now.saturating_sub(since) < REACH_WAIT_MS {
        Some("waiting")
    } else {
        Some("missing")
    }
}

/// A credential was accepted for `pty`; update the copy the panel reads and
/// wake the topic when that agent's answer changed (first contact or after a
/// takeover).
pub(crate) fn contact_changed(app: &AppHandle, pty: u32) {
    let contacts = app
        .try_state::<crate::modules::control::ControlState>()
        .map(|state| state.contacts());
    let Some(workers) = app.try_state::<Mutex<Workers>>() else {
        return;
    };
    let needs = {
        let Ok(mut host) = workers.lock() else {
            return;
        };
        match contacts {
            Some(contacts) => host.sync_contacts(contacts, pty),
            None => false,
        }
    };
    if needs {
        panel_topic::sync(app, None);
    }
}

/// The exit of a worker's terminal closes no tab in a window: the host closes
/// it, or it stays and says what happened.
pub(crate) fn keeps_exited_tab(app: &AppHandle, model: &Workspace, pane: u32) -> bool {
    app.try_state::<Mutex<Workers>>()
        .is_some_and(|state| state.lock().is_ok_and(|host| host.keeps_exited(model, pane)))
}

fn run_status(run: &Live) -> &'static str {
    if run.complete {
        "complete"
    } else if run.report_state.as_deref() == Some("question") {
        "question"
    } else if run.report_state.as_deref() == Some("failed") {
        "failed"
    } else if run.report.is_some() {
        "reported"
    } else if run.manual {
        "manual"
    } else if run.paste.is_some() {
        "waiting_paste"
    } else {
        "running"
    }
}

/// The word a caller and the panel get for how a run starts.
fn conversation(continues: bool) -> &'static str {
    if continues {
        "continues"
    } else {
        "new"
    }
}

fn stoppable(run: &Live, space: &str, epoch: u64, revision: u64) -> bool {
    run.space == space && run.epoch == epoch && run.revision == revision && !run.manual && !run.hidden
}

/// Resolve `artifact` under the trusted `root`; an absolute path is given back
/// relative to it. Rejects `..` and everything that leads outside, also through
/// a symlink, and requires a regular file.
fn confine_to_root(root: &str, artifact: &str) -> Result<(String, String), String> {
    let base = dunce::canonicalize(root).map_err(|_| "not_found")?;
    let given = Path::new(artifact);
    let allowed = |part| match part {
        Component::Normal(_) => true,
        Component::Prefix(_) | Component::RootDir => given.is_absolute(),
        Component::CurDir | Component::ParentDir => false,
    };
    if !given.components().all(allowed) {
        return Err("permission_denied".into());
    }
    let target = dunce::canonicalize(base.join(given)).map_err(|_| "not_found")?;
    let inside = target.strip_prefix(&base).ok().filter(|_| target.is_file());
    let inside = inside.ok_or("permission_denied")?;
    let relative = if given.is_absolute() {
        let parts: Option<Vec<_>> = inside.iter().map(|part| part.to_str()).collect();
        parts.ok_or("not_found")?.join("/")
    } else {
        artifact.to_owned()
    };
    let base = base.to_str().ok_or("not_found")?.to_owned();
    Ok((base, relative))
}

/// What an agent hears when the file it attached is refused. One answer for a
/// missing file and for one outside, so it does not tell which files exist.
fn file_refused(error: String) -> String {
    match error.as_str() {
        "not_found" | "permission_denied" => "not_found:The file must exist in the workspace \
            folder. Save it there and send this again, or leave artifact out and put the path in \
            the message."
            .into(),
        _ => error,
    }
}

/// A reported result authorizes opening only when its recorded root still
/// canonicalizes to the worker's current root and the path matches exactly.
fn artifact_authorized<'a>(
    mut results: impl Iterator<Item = &'a mailbox::ResultRef>,
    base: &str,
    artifact: &str,
) -> bool {
    results.any(|r| {
        dunce::canonicalize(&r.root).is_ok_and(|sent| sent.to_str() == Some(base))
            && r.path.as_deref() == Some(artifact)
    })
}

fn resolve_in_root(root: &str, artifact: &str) -> Result<String, String> {
    let (base, relative) = confine_to_root(root, artifact)?;
    Path::new(&base)
        .join(relative)
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| "not_found".into())
}

/// The largest file a report may refer to; the editor reads no larger one.
const MAX_RESULT_BYTES: u64 = 10 * 1024 * 1024;

fn result_file(root: &str, artifact: &str) -> Result<mailbox::ResultRef, String> {
    let target = resolve_in_root(root, artifact)?;
    if std::fs::metadata(target).map_err(|_| "not_found")?.len() > MAX_RESULT_BYTES {
        return Err("too_large".into());
    }
    let (root, path) = confine_to_root(root, artifact)?;
    Ok(mailbox::ResultRef { root, path: Some(path) })
}

fn visible_leaf(
    app: &AppHandle,
    model: &Workspace,
    space: &str,
    tab: u32,
    pane: u32,
    pty: u32,
) -> Result<(), String> {
    let leaf = terminal_leaf(model, tab, pane).ok_or("stale_context")?;
    if leaf.0.private || leaf.1.id != space {
        return Err("stale_context".into());
    }
    match app.state::<PtyState>().pane_target(pane, Some(pty)) {
        Some(_) => Ok(()),
        None => Err("stale_context".into()),
    }
}

/// A run still expects the brief Tyller is typing for it.
fn typing_run(run: &Live, space: &str, pty: u32) -> bool {
    run.space == space && run.pty == pty && !run.manual && !run.hidden && run.paste.is_some()
}

fn worker_still(app: &AppHandle, space: &str, run_id: &str, pty: u32) -> bool {
    let state = app.state::<Mutex<Workers>>();
    app.state::<WorkspaceService>()
        .with_session(|s| {
            let Ok(host) = state.lock() else { return Ok(false) };
            let attached = host.live.get(run_id).is_some_and(|run| {
                visible_leaf(app, &s.model, space, run.tab, run.pane, pty).is_ok()
            });
            Ok(host.still_typing(run_id, space, pty, attached))
        })
        .unwrap_or(false)
}

fn coordinator_still(app: &AppHandle, space: &str, pty: u32) -> bool {
    let state = app.state::<Mutex<Workers>>();
    app.state::<WorkspaceService>()
        .with_session(|s| {
            let Ok(host) = state.lock() else { return Ok(false) };
            let attached = host.coordinators.get(space).is_some_and(|c| {
                visible_leaf(app, &s.model, space, c.tab, c.pane, pty).is_ok()
            });
            Ok(host.still_coordinator(space, pty, attached))
        })
        .unwrap_or(false)
}

/// Types the brief on its own thread and publishes every result; never logs
/// the text itself. Returns whether the thread started; on failure the caller
/// keeps the text and drops the typing mark without taking any lock again.
fn type_brief_in_background(
    app: &AppHandle,
    label: &str,
    space: &str,
    pty: u32,
    text: String,
    still: impl Fn(&AppHandle) -> bool + Send + 'static,
    store: impl FnOnce(&AppHandle, TypeBrief) + Send + 'static,
) -> bool {
    type_brief_with_spawn(app, label, space, pty, text, still, store, |work| {
        std::thread::Builder::new()
            .name("tyller-type-brief".into())
            .spawn(work)
            .map(|_| ())
    }, panel_topic::sync)
}

#[allow(clippy::too_many_arguments)]
fn type_brief_with_spawn<R: tauri::Runtime>(
    app: &AppHandle<R>,
    label: &str,
    space: &str,
    pty: u32,
    text: String,
    still: impl Fn(&AppHandle<R>) -> bool + Send + 'static,
    store: impl FnOnce(&AppHandle<R>, TypeBrief) + Send + 'static,
    spawn: impl FnOnce(Box<dyn FnOnce() + Send>) -> std::io::Result<()>,
    sync: impl FnOnce(&AppHandle<R>, Option<&str>) + Send + 'static,
) -> bool {
    let thread_app = app.clone();
    let space = space.to_owned();
    let label = label.to_owned();
    log::info!("workers: typing brief target={label} space={space} pty={pty}");
    let thread_label = label.clone();
    let thread_space = space.clone();
    let sync_space = space.clone();
    let work = Box::new(move || {
        let result = match thread_app.state::<PtyState>().session_handle(pty) {
            Some(session) => session.type_brief(&text, || still(&thread_app)),
            None => TypeBrief::Stopped,
        };
        log::info!(
            "workers: typed brief target={thread_label} space={thread_space} pty={pty} result={result:?}"
        );
        store(&thread_app, result);
        sync(&thread_app, Some(&sync_space));
    });
    if spawn(work).is_err() {
        log::warn!("workers: typing thread could not start target={label} space={space} pty={pty}");
        return false;
    }
    true
}

fn type_worker_brief(app: &AppHandle, space: &str, run_id: &str, pty: u32, text: String) -> bool {
    let still_space = space.to_owned();
    let still_run = run_id.to_owned();
    let store_space = space.to_owned();
    let store_run = run_id.to_owned();
    type_brief_in_background(
        app,
        run_id,
        space,
        pty,
        text,
        move |app| worker_still(app, &still_space, &still_run, pty),
        move |app, result| {
            let state = app.state::<Mutex<Workers>>();
            if let Ok(mut host) = state.lock() {
                host.worker_typed(&store_space, &store_run, pty, result);
            };
        },
    )
}

fn type_coordinator_brief(app: &AppHandle, space: &str, pty: u32, text: String) -> bool {
    let still_space = space.to_owned();
    let store_space = space.to_owned();
    type_brief_in_background(
        app,
        "coordinator",
        space,
        pty,
        text,
        move |app| coordinator_still(app, &still_space, pty),
        move |app, result| {
            let state = app.state::<Mutex<Workers>>();
            if let Ok(mut host) = state.lock() {
                host.coordinator_typed(&store_space, pty, result);
            };
        },
    )
}

impl Workers {
    /// Frees the slots of undecided reviews in `space` that match `which`.
    fn void_reviews(&mut self, space: &str, which: impl Fn(&Ticket) -> bool) {
        let Self { tickets, registry, .. } = self;
        tickets.retain(|_, t| {
            let void = t.space == space && t.is_pending() && which(t);
            if void {
                registry.abandon_batch(&t.batch.batch_id);
            }
            !void
        });
    }

    /// The full path of a file that this run reported or was sent, inside the
    /// Space's current folder. The finished list is kept per folder.
    fn reported_file(
        &self,
        space: &str,
        root: &str,
        run_id: &str,
        artifact: &str,
    ) -> Result<String, String> {
        let base = dunce::canonicalize(root).map_err(|_| "not_found")?;
        let base = base.to_str().ok_or("not_found")?;
        let authorized = if let Some(run) = self.live.get(run_id) {
            run.inbox.list(run_id).is_ok_and(|messages| {
                let sent = messages.iter().filter_map(|m| m.result.as_ref());
                artifact_authorized(sent.chain(run.artifact.as_ref()), base, artifact)
            })
        } else {
            self.tasks
                .finished(space)
                .iter()
                .find(|task| task.task_id == run_id)
                .ok_or("stale_context")?
                .artifact
                .as_deref()
                == Some(artifact)
        };
        if !authorized {
            return Err("permission denied".into());
        }
        resolve_in_root(base, artifact)
    }

    fn missing_review(&self, approval_id: &str) -> String {
        if self.registry.approval_expired(approval_id) {
            "This review expired after 10 minutes. Choose Edit draft and review it again.".into()
        } else {
            "stale_context".into()
        }
    }

    /// Reservations made under the older settings are void; free their slots.
    /// An approval that is already starting fails on the digest instead.
    fn settings_saved(&mut self, space: &str, mcp: bool) {
        self.void_reviews(space, |_| true);
        if !mcp {
            self.coordinators.remove(space);
            self.coordinator_ended(space, clock());
        } else if let Some(c) = self.coordinators.get_mut(space) {
            if let Some(allow) = c.allow.take() {
                allow::log_allow_end(space, allow.id, "settings_changed");
            }
            c.settings_changed();
        }
    }

    /// Drops an allowance that no longer fits this Space, settings or caller.
    fn prune_allow(
        &mut self,
        app: &AppHandle,
        meta: &SpaceMeta,
        team: &Team,
        settings: &tyller_state::settings::Settings,
        root: &str,
        space: &str,
    ) {
        let Some(c) = self.coordinators.get_mut(space) else {
            return;
        };
        let ended = match c.allow.as_ref() {
            Some(allow) => allow
                .validate(app, meta, team, settings, root)
                .err()
                .map(|reason| (allow.id, reason)),
            None => None,
        };
        if let Some((id, reason)) = ended {
            c.allow = None;
            allow::log_allow_end(space, id, &reason);
        }
    }

    pub(super) fn clear_tasks(&mut self, space: &str, permissions: Permissions) -> Result<(), String> {
        if !permissions.allows(Permission::Assign) {
            return Err("permission denied".into());
        }
        self.tasks.clear(space);
        self.tasklists.clear_closed(space);
        self.prune_finished_reach();
        Ok(())
    }

    fn prune_finished_reach(&mut self) {
        let Workers { tasks, finished_reach, .. } = self;
        finished_reach.retain(|id, _| tasks.contains_finished(id));
    }

    fn live_task_runs(&self, space: &str, task: u32) -> Vec<String> {
        let Some(task) = self.tasklists.task(space, task) else {
            return Vec::new();
        };
        task.runs
            .iter()
            .filter(|id| {
                self.live
                    .get(*id)
                    .is_some_and(|run| run.space == space && !run.hidden)
            })
            .cloned()
            .collect()
    }

    fn coordinator_ended(&mut self, space: &str, now: u64) -> usize {
        let live_runs: Vec<String> = self
            .live
            .iter()
            .filter(|(_, run)| run.space == space && !run.hidden)
            .map(|(id, _)| id.clone())
            .collect();
        self.tasklists.coordinator_ended(space, &live_runs, now)
    }

    /// A proposal a person is reviewing or that is starting still counts.
    fn follow_proposals(&mut self, space: &str, now: u64) {
        let open: Vec<u32> = self
            .coordinators
            .get(space)
            .filter(|c| c.live)
            .into_iter()
            .flat_map(|c| c.proposals.values())
            .filter(|p| p.until > now)
            .filter_map(|p| p.member.as_ref().or(p.claimed_member.as_ref())?.task)
            .collect();
        self.tasklists.follow_proposals(space, &open, now);
    }

    fn close_task_side_effects(&mut self, space: &str, task: u32, now: u64) {
        if let Some(c) = self.coordinators.get_mut(space) {
            c.proposals.retain(|_, p| {
                p.member.as_ref().and_then(|m| m.task) != Some(task)
            });
        }
        let runs: Vec<String> = self
            .tasklists
            .task(space, task)
            .map(|t| t.runs.clone())
            .unwrap_or_default();
        for id in runs {
            if let Some(run) = self.live.get_mut(&id) {
                if run.space == space && run.report_state.as_deref() == Some("question") {
                    run.report_state = None;
                    run.updated_at = now;
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn set_task_status(
        &mut self,
        view: &HostView,
        task: u32,
        revision: u64,
        status: task_list::Status,
        stop_worker: bool,
        now: u64,
        mut stop: impl FnMut(&Live) -> Result<(), String>,
    ) -> Result<(), String> {
        if !view.permissions.allows(Permission::Assign) {
            return Err("permission denied".into());
        }
        let space = view.scope.space_id.as_str();
        let current = self
            .tasklists
            .task(space, task)
            .cloned()
            .ok_or("not_found")?;
        if current.revision != revision {
            return Err("stale_context".into());
        }
        let live_runs = if status == task_list::Status::Canceled {
            self.live_task_runs(space, task)
        } else {
            Vec::new()
        };
        let to_stop: Vec<String> = live_runs
            .into_iter()
            .filter(|id| {
                self.live
                    .get(id)
                    .is_some_and(|run| !(run.taken_over || run.manual))
            })
            .collect();
        if !to_stop.is_empty() {
            if !stop_worker {
                return Err("worker_running".into());
            }
            if !view.permissions.allows(Permission::Stop) {
                return Err("permission denied".into());
            }
        }
        let before = self.tasklists.list_and_dirty(space);
        let update = self
            .tasklists
            .update_person(
                space,
                task,
                revision,
                task_list::Change {
                    status: Some(status),
                    ..Default::default()
                },
                now,
            )
            .map_err(tasks::error_code)?;
        if status == task_list::Status::Canceled && stop_worker {
            for id in to_stop {
                let stopped = match self.live.get(&id) {
                    Some(run) => stop(run),
                    None => Ok(()),
                };
                if let Err(error) = stopped {
                    if let Some((list, dirty)) = before.clone() {
                        self.tasklists.restore(space, list, dirty);
                    }
                    return Err(error);
                }
                let pty = self.live.get(&id).map(|run| run.pty).unwrap_or(0);
                let _ = self.registry.record_exit(view, &id, &pty.to_string());
                self.leave(&id, Some(tasks::STOPPED_BY_PERSON));
            }
        }
        if update.changed && status.is_closed() {
            self.close_task_side_effects(space, task, now);
        }
        Ok(())
    }

    pub(super) fn end_allow(&mut self, space: &str, permissions: Permissions) -> Result<(), String> {
        if !allow::may_end_allow(permissions) {
            return Err("permission denied".into());
        }
        if let Some(c) = self.coordinators.get_mut(space) {
            if let Some(allow) = c.allow.take() {
                allow::log_allow_end(space, allow.id, "ended");
            }
        }
        Ok(())
    }

    pub(super) fn unbind(&mut self, space: &str, manage: bool, mcp: bool) -> Result<(), String> {
        if !manage {
            return Err("permission denied".into());
        }
        if !mcp {
            return Err("MCP disabled".into());
        }
        self.coordinators.remove(space);
        self.coordinator_ended(space, clock());
        Ok(())
    }

    fn still_typing(&self, run_id: &str, space: &str, pty: u32, attached: bool) -> bool {
        attached && self.live.get(run_id).is_some_and(|run| typing_run(run, space, pty))
    }

    fn still_coordinator(&self, space: &str, pty: u32, attached: bool) -> bool {
        attached
            && self.coordinators.get(space).is_some_and(|c| {
                c.live && !c.by_hand && c.pty == pty && c.paste.is_some()
            })
    }

    /// Records a typing result unless the run was taken over or dismissed.
    fn worker_typed(&mut self, space: &str, run_id: &str, pty: u32, result: TypeBrief) {
        let Some(run) = self.live.get_mut(run_id) else { return };
        if typing_run(run, space, pty) {
            run.type_result(result);
        }
    }

    /// Records a typing result for a coordinator that Tyller started.
    fn coordinator_typed(&mut self, space: &str, pty: u32, result: TypeBrief) {
        let Some(c) = self.coordinators.get_mut(space) else { return };
        if c.pty == pty && c.live && !c.by_hand && c.paste.is_some() {
            c.type_result(result);
        }
    }

    fn dismiss_brief(&mut self, view: &HostView, run_id: &str, revision: u64) -> Result<(), String> {
        let run = self
            .live
            .get_mut(run_id)
            .filter(|r| stoppable(r, &view.scope.space_id, view.activation_epoch, revision))
            .ok_or("stale_context")?;
        // Older pages have a button for it.
        run.hand_over();
        Ok(())
    }

    pub(super) fn run_for_pty(&self, space_id: &str, pty: u32) -> Option<String> {
        self.live
            .iter()
            .find(|(_, run)| run.space == space_id && run.pty == pty)
            .map(|(id, _)| id.clone())
            // Its last tokens may be read only after it has exited.
            .or_else(|| {
                let past = self.exited.iter().find(|p| p.space == space_id && p.pty == pty)?;
                Some(past.run.clone())
            })
    }

    pub(super) fn run_name(&self, run: &str) -> Option<String> {
        let past = || self.exited.iter().find(|p| p.run == run).map(|p| &p.name);
        self.live.get(run).map(|r| &r.name).or_else(past).filter(|name| !name.is_empty()).cloned()
    }
}
pub(crate) enum Caller {
    Desktop(String),
    Browser(AccessScope),
}
impl Caller {
    /// The authority of the host, with its own session, not of a stored device.
    pub(super) fn host(meta: &SpaceMeta) -> Caller {
        Caller::Desktop(format!("host:{}", meta.window()))
    }
    pub(super) fn host_session(meta: &SpaceMeta) -> Result<String, String> {
        fingerprint(("host", meta.window()))
    }
    fn context(&self, app: &AppHandle, meta: &SpaceMeta) -> Result<(String, Permissions), String> {
        let mut permissions = Permissions::none();
        let session = match self {
            Caller::Desktop(label) => {
                let host = label.strip_prefix("host:");
                let window = host.unwrap_or(label);
                if meta.window() != window {
                    return Err("wrong workspace window".into());
                }
                permissions = permissions
                    .allow(Permission::Assign)
                    .allow(Permission::Approve)
                    .allow(Permission::Takeover)
                    .allow(Permission::Stop);
                if host.is_some() {
                    Self::host_session(meta)?
                } else {
                    fingerprint(("desktop", label))?
                }
            }
            Caller::Browser(scope) => {
                permissions = browser_rights(
                    &app.state::<WebRemoteState>().devices(),
                    scope,
                    meta,
                )?;
                fingerprint((
                    "browser",
                    &scope.device_id,
                    &scope.session_id,
                    &scope.document_id,
                    scope.grant_epoch,
                ))?
            }
        };
        Ok((session, permissions))
    }
}
/// An automatic start gets its own owner key so it never replaces an open
/// review of a person.
fn ticket_owner(caller: &Caller, override_key: Option<&str>) -> String {
    match override_key {
        Some(owner) => owner.to_owned(),
        None => match caller {
            Caller::Desktop(label) => label.clone(),
            Caller::Browser(scope) => scope.device_id.clone(),
        },
    }
}

pub(super) fn browser_manage(
    devices: &crate::modules::web_remote::devices::DeviceStore,
    scope: &AccessScope,
    space_id: &str,
) -> bool {
    devices
        .orchestration_grant(&scope.device_id, scope.grant_epoch, space_id)
        .is_some_and(|g| g.manage)
}

pub(super) fn browser_rights(
    devices: &crate::modules::web_remote::devices::DeviceStore,
    scope: &AccessScope,
    meta: &SpaceMeta,
) -> Result<Permissions, String> {
    if !scope.space_ids.contains(&meta.id) {
        return Err("not granted".into());
    }
    let grant = devices
        .orchestration_grant(&scope.device_id, scope.grant_epoch, &meta.id)
        .filter(|g| g.view)
        .ok_or(
            "View permission is missing: this device cannot see the workers here. \
             Allow it in Settings on the computer running Tyller.",
        )?;
    let mut permissions = Permissions::none();
    if grant.stop {
        permissions = permissions.allow(Permission::Stop);
    }
    if grant.assign {
        permissions = permissions.allow(Permission::Assign);
    }
    if grant.approve {
        permissions = permissions.allow(Permission::Approve);
    }
    if grant.takeover {
        permissions = permissions.allow(Permission::Takeover);
    }
    Ok(permissions)
}

fn failure(e: RegistryError) -> String {
    e.code().into()
}
fn agent_settings(app: &AppHandle) -> tyller_state::settings::Settings {
    app.state::<SettingsStore>().read_settings(Clone::clone)
}
/// Every worker request passes here first, under the workspace lock.
fn check_enabled(meta: &SpaceMeta, activation_epoch: u64) -> Result<(), String> {
    let pref = meta.orchestration.unwrap_or_default();
    if !pref.enabled {
        return Err("orchestration_disabled".into());
    }
    if u64::from(pref.activation_epoch) != activation_epoch {
        return Err("stale_context".into());
    }
    Ok(())
}
fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

impl Workers {
    fn refresh(&mut self, app: &AppHandle, view: &HostView, model: &Workspace) {
        if let Some(state) = app.try_state::<crate::modules::control::ControlState>() {
            self.contacts = state.contacts();
        }
        let ended = match self.coordinators.get_mut(&view.scope.space_id) {
            Some(c) => {
                let was_live = c.live;
                c.refresh(app, model, view);
                was_live && !c.live
            }
            None => false,
        };
        self.refresh_runs(&app.state::<PtyState>(), view, model);
        self.watch_pastes(app);
        if ended {
            if let Some(c) = self.coordinators.get_mut(&view.scope.space_id) {
                c.cancel_proposals();
            }
            self.coordinator_ended(&view.scope.space_id, clock());
        }
        self.follow_proposals(&view.scope.space_id, clock());
        self.forget_exited(&view.scope.space_id, view.activation_epoch);
    }

    /// Enter in a tab changes nothing else that would wake the panel.
    fn watch_pastes(&mut self, app: &AppHandle) {
        for (id, run) in &mut self.live {
            if run.watched || run.paste.is_none() {
                continue;
            }
            let Some(session) = app.state::<PtyState>().session_handle(run.pty) else { continue };
            run.watched = true;
            let (app, id, mut enter) = (app.clone(), id.clone(), session.submitted());
            tauri::async_runtime::spawn(async move {
                while enter.changed().await.is_ok() {
                    let (app, id) = (app.clone(), id.clone());
                    let waits = fs::blocking(move || {
                        panel_topic::sync(&app, None);
                        let host = app.state::<Mutex<Workers>>();
                        let host = host.lock().map_err(|_| "worker registry unavailable")?;
                        Ok(host.live.get(&id).is_some_and(|run| run.paste.is_some()))
                    });
                    if waits.await != Ok(true) {
                        break;
                    }
                }
            });
        }
    }

    /// Replaces the contact copy; true when that pty's answer for a tracked
    /// agent changed, so the panel topic has to be woken.
    pub(super) fn sync_contacts(&mut self, contacts: HashMap<u32, u64>, pty: u32) -> bool {
        let old = std::mem::replace(&mut self.contacts, contacts);
        let new_at = self.contacts.get(&pty).copied();
        let changed = |floor: u64| {
            old.get(&pty).copied().is_none_or(|at| at < floor)
                && new_at.is_some_and(|at| at >= floor)
        };
        self.coordinators
            .values()
            .any(|c| c.pty == pty && changed(c.started_at))
            || self
                .live
                .values()
                .any(|r| r.pty == pty && changed(r.reach_since))
    }

    fn keeps_exited(&self, model: &Workspace, pane: u32) -> bool {
        let shown = |tab, pty| {
            terminal_leaf(model, tab, pane)
                .is_some_and(|(t, _)| continuation::shows(&t.tree, pane, pty))
        };
        self.live.values().any(|r| r.pane == pane && shown(r.tab, r.pty))
            || self.tasks.ended_tabs().iter().any(|e| e.pane == pane && shown(e.tab, e.pty))
    }

    fn refresh_runs(&mut self, state: &PtyState, view: &HostView, model: &Workspace) {
        let mut gone = Vec::new();
        for (id, run) in &mut self.live {
            if run.space != view.scope.space_id {
                continue;
            }
            let target = state.pane_target(run.pane, Some(run.pty));
            run.seen_freebuff |= target.as_ref().is_some_and(|t| t.link.is_freebuff());
            if run.talk.ended() || target.is_none() {
                let _ = self.registry.record_exit(view, id, &run.pty.to_string());
                gone.push(id.clone());
            } else {
                run.look(state);
                run.follow_tab(model, view.activation_epoch);
            }
        }
        for id in gone {
            self.retire(&id);
        }
        self.tickets.retain(|_, v| v.deadline >= view.now_ms);
    }

    /// Decisions that wait in one Space: all of them, or only what the given
    /// session may decide.
    fn waiting(&self, space: &str, viewer: Option<(&str, Permissions)>) -> usize {
        let now = clock();
        let may = |p| viewer.is_none_or(|(_, permissions)| permissions.allows(p));
        let (may_assign, may_approve, may_stop) = (
            may(Permission::Assign),
            may(Permission::Approve),
            may(Permission::Stop),
        );
        let c = self.coordinators.get(space).filter(|c| c.live);
        let session = viewer.map(|(session, _)| session);
        let mut counted = std::collections::HashSet::new();
        for task in self
            .tasklists
            .tasks(space)
            .iter()
            .filter(|task| !task.status.is_closed())
        {
            let needs = task.status == task_list::Status::NeedsYou && may_assign
                || tasks::reasons(task, space, &self.live, session, c, now)
                    .iter()
                    .any(|reason| match reason {
                        task_list::Reason::Approval => may_assign && may_approve,
                        task_list::Reason::Question | task_list::Reason::Brief => may_assign,
                        task_list::Reason::Stop => may_stop,
                    });
            if needs {
                counted.insert(task.id);
            }
        }
        // A finished worker keeps its terminal while its task is closed, and the
        // coordinator can still ask to stop it.
        let finished: std::collections::HashSet<_> = c
            .filter(|_| may_stop)
            .into_iter()
            .flat_map(|c| c.stops.values().map(move |stop| (c, stop)))
            .filter(|(c, stop)| {
                stop.until > now
                    && self.live.get(&stop.run).is_some_and(|run| {
                        run.space == space
                            && stop.matches(run, session.unwrap_or(&run.owner_session), c.pty)
                    })
                    && !self.tasklists.tasks(space).iter().any(|task| {
                        !task.status.is_closed() && task.runs.contains(&stop.run)
                    })
            })
            .map(|(_, stop)| &stop.run)
            .collect();
        counted.len() + finished.len()
    }

    /// Only an explicit takeover can be returned, and only to the coordinator
    /// that owned the run, still bound under the same activation.
    fn returnable(&self, run_id: &str, run: &Live, epoch: u64) -> bool {
        run.manual
            && !run.hidden
            && run.epoch == epoch
            && self.registry.human_controlled(run_id)
            && self
                .coordinators
                .get(&run.space)
                .is_some_and(|c| c.live && run.coordinator == Some(c.pty))
    }

    fn take_over(&mut self, view: &HostView, run_id: &str, revision: u64) -> Result<(), String> {
        let run = self
            .live
            .get_mut(run_id)
            .filter(|r| r.space == view.scope.space_id && !r.manual && r.revision == revision)
            .ok_or("stale_context")?;
        let changed = self.registry.takeover(view, run_id, revision).map_err(failure)?;
        run.manual = true;
        run.taken_over = true;
        run.reach_tools = false;
        run.reach_since = clock();
        run.paste_state = None;
        run.talk.lose();
        run.revision = changed.worker_revision;
        run.inbox.withdraw_all();
        Ok(())
    }

    fn return_run(&mut self, view: &HostView, run_id: &str, revision: u64) -> Result<(), String> {
        self.live
            .get(run_id)
            .filter(|r| r.space == view.scope.space_id && r.revision == revision)
            .filter(|r| self.returnable(run_id, r, view.activation_epoch))
            .ok_or("stale_context")?;
        // A completion the coordinator prepared before the takeover is stale too.
        let seq = self.report_seq.checked_add(1).ok_or("revision_overflow")?;
        let revision = self.registry.give_back(view, run_id, revision).map_err(failure)?;
        self.report_seq = seq;
        let run = self.live.get_mut(run_id).ok_or("stale_context")?;
        run.manual = false;
        run.revision = revision;
        run.task_revision = seq;
        Ok(())
    }

    fn snapshot(&self, view: &HostView) -> Value {
        let now = clock();
        let mut runs = Vec::new();
        for (id, run) in &self.live {
            if run.hidden || run.space != view.scope.space_id {
                continue;
            }
            let child = run.coordinator.is_some()
                && self.coordinators.get(&run.space).is_some_and(|c| {
                    c.live && Some(c.pty) == run.coordinator
                });
            let mut row = json!({"runId":id,"tabId":run.tab,"tabName":run.name,"revision":run.revision,
                "title":run.title,"startedAt":run.started_at,"updatedAt":run.updated_at,
                "provider":run.provider,"report":run.report,"complete":run.complete,
                "role":run.role,"status":run_status(run),"child":child,
                "canTakeover":!run.manual && view.permissions.allows(Permission::Takeover),
                "canReturn":view.permissions.allows(Permission::Takeover)
                    && self.returnable(id, run, view.activation_epoch),
                "canStop":!run.manual && view.permissions.allows(Permission::Stop),
                "canSend":!run.manual && !run.complete && view.permissions.allows(Permission::Assign),
                "messages":run.inbox.list(id).map(|m| m.into_iter().map(|e| json!({"sender":e.sender,
                    "text":e.text,"artifact":e.result.and_then(|r|r.path)})).collect::<Vec<_>>())
                    .unwrap_or_default()});
            if run.is_free() {
                row["free"] = json!(true);
            }
            // Only a person writes to Freebuff, in its own tab.
            if run.is_freebuff() {
                row["byHand"] = json!(true);
            }
            if let Some(reach) = run.reach(&self.contacts, now) {
                row["reach"] = json!(reach);
            }
            if let Some(model) = &run.model {
                row["model"] = json!(model);
            }
            if let Some(result) = &run.artifact {
                row["artifact"] = json!(result.path);
            }
            // The brief can hold team instructions; only who may assign reads it.
            if matches!(run_status(run), "waiting_paste" | "running")
                && view.permissions.allows(Permission::Assign)
            {
                if let Some(brief) = run.paste.as_ref().or(run.handed.as_ref()) {
                    row["brief"] = json!(brief);
                }
                if let Some(state) = run.paste_state {
                    row["pasteState"] = json!(state);
                }
            }
            runs.push(row);
        }
        runs.sort_by_key(|r| r["tabId"].as_u64());
        let finished: Vec<_> = self
            .tasks
            .finished(&view.scope.space_id)
            .iter()
            .map(|task| {
                let mut value = task.json();
                if let Some(reach) = self.finished_reach.get(&task.task_id) {
                    value["reach"] = json!(reach);
                }
                if self.tasks.stopped_by_coordinator(&task.task_id) {
                    value["stoppedBy"] = json!("coordinator");
                }
                value
            })
            .collect();
        let tasks: Vec<Value> = self
            .tasklists
            .tasks(&view.scope.space_id)
            .iter()
            .map(|task| {
                let reason = tasks::reasons(
                    task,
                    &view.scope.space_id,
                    &self.live,
                    Some(&view.scope.session_id),
                    self.coordinators.get(&view.scope.space_id),
                    now,
                )
                .into_iter()
                .next();
                tasks::task_json(task, reason, false)
            })
            .collect();
        let ended: Vec<_> = self
            .tasks
            .ended_tabs()
            .iter()
            .filter(|e| e.space == view.scope.space_id)
            .map(tasks::EndedTab::json)
            .collect();
        json!({"runs":runs,"finished":finished,"tasks":tasks,"ended":ended,
            "canSetStatus":view.permissions.allows(Permission::Assign),
            "canClear":view.permissions.allows(Permission::Assign)})
    }
}

#[tauri::command]
pub(crate) async fn orchestration_workers(
    webview: Webview,
    request: Value,
) -> Result<Value, String> {
    let app = workspace_app(&webview)?;
    dispatch(app, Caller::Desktop(webview.label().to_owned()), request).await
}

pub(crate) async fn dispatch(
    app: AppHandle,
    caller: Caller,
    input: Value,
) -> Result<Value, String> {
    let req: Request = serde_json::from_value(input).map_err(|_| "invalid_request")?;
    fs::blocking(move || {
        // The first login capture can take seconds: do it before any lock.
        if captures_login_path(&req.action) {
            crate::modules::agent_command::find_freebuff_auth(&app);
        }
        let result = execute(&app, &caller, &req);
        // Also after an error: part of a batch may have started.
        panel_topic::sync(&app, Some(&req.space_id));
        result
    })
    .await
}

fn captures_login_path(action: &Action) -> bool {
    matches!(
        action,
        Action::Reserve { .. } | Action::Approve { .. } | Action::StartCoordinator { .. }
    )
}

fn execute(app: &AppHandle, caller: &Caller, req: &Request) -> Result<Value, String> {
    execute_inner(app, caller, req, None)
}

/// The result of one automatic start, so the agent call can answer without
/// leaking raw errors.
enum AutoResult {
    Started,
    LimitReached(Value),
    Failed(String),
    Asked,
}

const START_FAILED: &str = "start_failed";

impl AutoResult {
    fn failed_reply(reason: &str) -> Value {
        json!({"status":"failed","reason":reason})
    }
}

/// Runs the automatic start outside the locks: Reserve then Approve, with the
/// compensation the start needs when either refuses. The calls are passed in
/// so tests can run the real decision path without the app.
fn auto_start_with(
    workers: &Mutex<Workers>,
    start: &delegation::PendingStart,
    cli: Option<&str>,
    reserve: impl FnOnce(&delegation::PendingStart) -> Result<Value, String>,
    approve: impl FnOnce(&delegation::PendingStart, &str) -> Result<Value, String>,
) -> AutoResult {
    let mut reserved: Option<String> = None;
    let outcome = match reserve(start) {
        Ok(reply) => match reply["approvalId"].as_str() {
            Some(approval_id) => {
                reserved = Some(approval_id.to_owned());
                approve(start, approval_id).map(|_| ())
            }
            None => Err("stale_context".to_owned()),
        },
        Err(error) => Err(error),
    };
    if outcome.is_ok() {
        if let Ok(mut host) = workers.lock() {
            if let Some(c) = host
                .coordinators
                .get_mut(&start.space_id)
                .filter(|c| c.pty == start.coordinator_pty && c.live)
            {
                c.remember_started(&start.proposal_id, &start.digest);
            }
        }
        allow::log_auto_start(&start.space_id, &start.member.provider, start.allow_id);
        return AutoResult::Started;
    }
    let error = outcome.err().unwrap_or_default();
    let always = start.allow_id.is_none();
    let result = if always && error == "limit_reached" {
        let advice = match workers.lock() {
            Ok(host) => allow::finished_own(
                &host.live,
                start.coordinator_pty,
                &start.space_id,
                start.activation_epoch,
                &start.host_session,
            ),
            Err(_) => false,
        };
        AutoResult::LimitReached(allow::limit_reached(advice, cli))
    } else if always {
        AutoResult::Failed(START_FAILED.to_owned())
    } else {
        AutoResult::Asked
    };
    if let Ok(mut host) = workers.lock() {
        // Never leave the reservation of this attempt behind (point 3).
        let (batch, pending, run_id) = match &reserved {
            Some(approval_id) => match host.tickets.get(approval_id) {
                Some(t) => (
                    Some(t.batch.batch_id.clone()),
                    t.is_pending(),
                    t.batch.members.first().map(|m| m.run_id.clone()),
                ),
                None => (None, false, None),
            },
            None => (None, false, None),
        };
        if let Some(batch) = batch {
            host.registry.abandon_batch(&batch);
        }
        if let (Some(approval_id), true) = (&reserved, pending) {
            host.tickets.remove(approval_id);
        }
        if always {
            if matches!(result, AutoResult::Failed(_)) {
                let now = clock();
                let run_id = run_id.unwrap_or_else(|| start.proposal_id.clone());
                let task = tasks::Task {
                    task_id: run_id.clone(),
                    title: start
                        .member
                        .title
                        .clone()
                        .unwrap_or_else(|| start.member.tab_name.clone()),
                    tab_name: start.member.tab_name.clone(),
                    provider: start.member.provider.clone(),
                    model: start.member.model.clone(),
                    role: start.member.role.clone(),
                    state: "failed".into(),
                    report: None,
                    artifact: None,
                    started_at: now,
                    ended_at: now,
                };
                host.tasks.finish(&start.space_id, task);
                host.prune_finished_reach();
                if let Some(task_id) = start.member.task {
                    let coordinator_live = host
                        .coordinators
                        .get(&start.space_id)
                        .is_some_and(|c| c.live);
                    let _ = host.tasklists.link_failed(
                        &start.space_id,
                        task_id,
                        &run_id,
                        None,
                        coordinator_live,
                        now,
                    );
                }
            }
            if let Some(c) = host.coordinators.get_mut(&start.space_id) {
                c.proposals.remove(&start.proposal_id);
            }
        } else {
            let same = host
                .coordinators
                .get(&start.space_id)
                .is_some_and(|c| c.pty == start.coordinator_pty && c.live);
            if let Some(c) = host.coordinators.get_mut(&start.space_id) {
                if c.pty == start.coordinator_pty {
                    if let Some(allow) = c.allow.take() {
                        if Some(allow.id) == start.allow_id {
                            allow::log_allow_end(&start.space_id, allow.id, "start_failed");
                        } else {
                            c.allow = Some(allow);
                        }
                    }
                }
                if same {
                    if let Some(p) = c.proposals.get_mut(&start.proposal_id) {
                        if p.member.is_none() {
                            p.member = Some(start.member.clone());
                        }
                    }
                } else {
                    c.proposals.remove(&start.proposal_id);
                }
            }
        }
    }
    result
}

/// Starts one proposal without a click through the existing reserve and approve
/// path, outside the control request and the workers lock.
fn auto_start(app: &AppHandle, start: delegation::PendingStart) -> AutoResult {
    let state = app.state::<Mutex<Workers>>();
    let cli = app
        .try_state::<crate::modules::control::ControlState>()
        .and_then(|state| state.cli_path());
    auto_start_with(
        state.inner(),
        &start,
        cli.as_deref(),
        |start| {
            let reserve = Request {
                space_id: start.space_id.clone(),
                activation_epoch: start.activation_epoch,
                boot_id: start.boot_id.clone(),
                action: Action::Reserve {
                    request_id: start.request_id.clone(),
                    members: vec![start.member.clone()],
                },
            };
            execute_inner(app, &start.caller, &reserve, Some(start))
        },
        |start, approval_id| {
            let approve = Request {
                space_id: start.space_id.clone(),
                activation_epoch: start.activation_epoch,
                boot_id: start.boot_id.clone(),
                action: Action::Approve {
                    request_id: start.request_id.clone(),
                    approval_id: approval_id.to_owned(),
                    members: vec![start.member.clone()],
                },
            };
            execute_inner(app, &start.caller, &approve, Some(start))
        },
    )
}

struct ReserveCall<'a> {
    host: &'a mut Workers,
    view: &'a HostView<'a>,
    pub space_id: &'a str,
    pub activation_epoch: u64,
    pub request_id: &'a str,
    pub members: &'a [Member],
    pub caller: &'a Caller,
    pub session: &'a str,
    pub root: &'a str,
    pub team_path: &'a Path,
    pub settings: &'a tyller_state::settings::Settings,
    pub model: &'a Workspace,
    pub valid_coordinator: &'a dyn Fn(&delegation::Coordinator, &Team) -> bool,
    pub live_process: &'a dyn Fn(&Live) -> bool,
    pub auto_start: Option<&'a delegation::PendingStart>,
    pub cli: Option<&'a str>,
}

struct ReservedReply {
    pub members: Vec<Value>,
    pub approval_id: String,
    pub briefs: Vec<String>,
}

fn reserve_action(call: ReserveCall<'_>) -> Result<ReservedReply, String> {
    let team = super::team_store::load(call.team_path)?;
    let valid = call
        .host
        .coordinators
        .get(call.space_id)
        .filter(|c| (call.valid_coordinator)(c, &team));
    if let Some(start) = call.auto_start {
        delegation::auto_guard(start, &team, valid)?;
    }
    let mut new_tasks = 0usize;
    for member in call.members {
        match member.task {
            Some(id) => {
                let task = call
                    .host
                    .tasklists
                    .task(call.space_id, id)
                    .ok_or("not_found")?;
                if task.status.is_closed()
                    && task.set_by == super::task_list::SetBy::Person
                    && call.auto_start.is_some()
                {
                    return Err("task_closed".into());
                }
            }
            None => new_tasks += 1,
        }
    }
    call.host.tasklists.check_queue_room(call.space_id, new_tasks)?;
    let coordinator = valid.map(|c| c.pty);
    let scope = ReviewScope {
        root: call.root,
        session: call.session,
        epoch: call.activation_epoch,
        coordinator,
        cli: call.cli,
    };
    let place = continuation::Place {
        model: call.model,
        space: call.space_id,
        root: call.root,
        epoch: call.activation_epoch,
        coordinator,
    };
    let resumes = call.host.resumes(&place, call.members);
    let Review { members: effective, continues, tools, digest, .. } =
        review(&scope, &team, call.settings, call.members, &resumes)?;
    let seats = call.host.seats(&place, call.members);
    if call.auto_start.is_some_and(|s| s.allow_id.is_some()) {
        for (i, member) in call.members.iter().enumerate() {
            if !call.host.ends_live(member, continues[i], seats[i].as_ref()) {
                continue;
            }
            let Some(origin) = member.origin.as_deref() else {
                continue;
            };
            if call
                .host
                .live
                .get(origin)
                .is_some_and(|run| (call.live_process)(run))
            {
                return Err("stale_context".into());
            }
        }
    }
    let members_view: Vec<Value> = call
        .members
        .iter()
        .enumerate()
        .map(|(i, m)| {
            delegation::member_view(
                call.host,
                call.settings,
                m,
                resumes.get(i).and_then(Option::as_deref),
                effective.get(i).and_then(|e| e.title.as_deref()),
                tools.get(i).copied().unwrap_or(false),
                seats[i].as_ref(),
            )
        })
        .collect();
    let key = fingerprint((&call.session, &call.space_id, call.activation_epoch, call.request_id))?;
    let deadline = call.view.now_ms + delegation::REVIEW_TTL_MS;
    let owner = ticket_owner(call.caller, call.auto_start.map(|s| s.owner_key.as_str()));
    call.host
        .void_reviews(call.space_id, |t| t.owner == owner && t.key != key);
    if call.host.tickets.len() >= 128 && !call.host.tickets.values().any(|t| t.key == key) {
        return Err("busy".into());
    }
    let specs = effective
        .iter()
        .zip(&seats)
        .map(|(m, seat)| {
            let used = |name: &str| {
                call.host.live.values().any(|r| r.space == call.space_id && r.name == name)
            };
            Ok(MemberSpec {
                // The old worker may have been taken over since the proposal.
                tab_name: if m.origin.is_some() && seat.is_none() {
                    continuation::free_name(&m.tab_name, used)
                } else {
                    m.tab_name.clone()
                },
                provider: m.provider.clone(),
                fingerprint: fingerprint(m)?,
                replaces: seat.as_ref().map(|p| p.run.clone()),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let batch = call
        .host
        .registry
        .reserve_batch(
            call.view,
            ReserveRequest {
                idempotency_key: key.clone(),
                fingerprint: digest.clone(),
                deadline_ms: deadline,
                members: specs,
            },
        )
        .map_err(failure)?;
    let approval_id = batch.approval_id.clone();
    let briefs = effective.iter().map(|m| m.brief.clone()).collect();
    let task_closed: Vec<u32> = call
        .members
        .iter()
        .filter_map(|member| member.task)
        .filter(|id| {
            call.host.tasklists.task(call.space_id, *id).is_some_and(|task| {
                task.status.is_closed() && task.set_by == super::task_list::SetBy::Person
            })
        })
        .collect();
    call.host.tickets.entry(approval_id.clone()).or_insert(Ticket {
        space: call.space_id.to_owned(),
        owner,
        key,
        digest,
        batch,
        deadline,
        state: TicketState::Pending,
        resumes,
        seats: seats.iter().map(|s| s.as_ref().map(|p| p.run.clone())).collect(),
        task_closed,
    });
    Ok(ReservedReply { members: members_view, approval_id, briefs })
}

/// An old worker that was asked to end, and the tab its next task goes on in.
struct Claimed {
    pty: u32,
    ended: crate::modules::pty::worker::Ended,
    seat: Option<continuation::Past>,
}

fn execute_inner(
    app: &AppHandle,
    caller: &Caller,
    req: &Request,
    auto: Option<&delegation::PendingStart>,
) -> Result<Value, String> {
    let service = app.state::<WorkspaceService>();
    let state = app.state::<Mutex<Workers>>();
    let members = match &req.action {
        Action::Reserve { members, .. } | Action::Approve { members, .. } => Some(members),
        _ => None,
    };
    // Release the workspace lock between admissions so OFF can cancel pending work.
    let count = if matches!(&req.action, Action::Approve { .. }) {
        members.map_or(1, |items| items.len().max(1))
    } else {
        1
    };
    let mut result = Value::Null;
    let mut replay = false;
    // Only the invocation that won approval may release the rest of the batch.
    // A concurrent retry must not cancel another caller's in-flight work.
    let mut admitted = None;
    // The old process of the current member while it ends.
    let mut claimed: Option<Claimed> = None;
    let mut i = 0;
    while i < count {
        let mut pending_writes = Vec::new();
        let flush = tasks::lock_flush();
        let admission = service.with_session(|s| {
            if s.stamp.boot_id.as_str() != req.boot_id {
                return Err("stale_context".into());
            }
            let meta = s
                .model
                .spaces()
                .iter()
                .find(|sp| sp.meta.id == req.space_id)
                .ok_or("unknown space")?
                .meta
                .clone();
            let meta = &meta;
            let (session, permissions) = caller.context(app, meta)?;
            let on = check_enabled(meta, req.activation_epoch);
            if matches!(req.action, Action::List) && on == Err("orchestration_disabled".into()) {
                let manage = match caller {
                    Caller::Desktop(_) => true,
                    Caller::Browser(scope) => {
                        browser_manage(&app.state::<WebRemoteState>().devices(), scope, &req.space_id)
                    }
                };
                return Ok(coordinator::list_off(&agent_settings(app), meta, manage, permissions));
            }
            on?;
            let cli = app
                .try_state::<crate::modules::control::ControlState>()
                .and_then(|state| state.cli_path());
            let cli = cli.as_deref();
            let scope = SpaceScope::new(&req.boot_id, &req.space_id, &session).map_err(failure)?;
            let view = HostView {
                scope: &scope,
                enabled: true,
                activation_epoch: req.activation_epoch,
                permissions,
                now_ms: clock(),
            };
            let mut host = state.lock().map_err(|_| "worker registry unavailable")?;
            let outcome = (|| -> Result<Value, String> {
            let root = meta.root.as_deref().unwrap_or_default();
            let team_path = super::team_store::path(&s.path, &req.space_id, root)?;
            let tasks_path = super::team_store::tasks_path(&s.path, &req.space_id, root)?;
            host.tasks.ensure(&req.space_id, tasks_path);
            host.ensure_tasklist(
                &req.space_id,
                super::task_list::tasklist_path(&s.path, &req.space_id, root)?,
            );
            host.registry.observe_control(&view).map_err(failure)?;
            host.refresh(app, &view, &s.model);
            let key = |id: &str| fingerprint((&session, &req.space_id, req.activation_epoch, id));
            let mut response = host.snapshot(&view);
            let manage = match caller {
                Caller::Desktop(_) => true,
                Caller::Browser(scope) => {
                    browser_manage(&app.state::<WebRemoteState>().devices(), scope, &req.space_id)
                }
            };
            // Repeat under the workspace lock for every admission. A space
            // may change location while a human reviews the assignment.
            if !matches!(
                &req.action,
                Action::List
                    | Action::Waiting
                    | Action::Takeover { .. }
                    | Action::StopRun { .. }
                    | Action::Cancel { .. }
            ) && (!meta.env.is_local()
                || s.model.is_remote_preserved(&meta.id)
                || !Path::new(root).is_absolute())
            {
                return Err("local workspace root required".into());
            }
            match &req.action {
                Action::DecideStop { id, allow } => {
                    if !permissions.allows(Permission::Stop) {
                        return Err("permission denied".into());
                    }
                    let team = super::team_store::load(&team_path)?;
                    let (run_id, pty, pane) = {
                        let c = host
                            .coordinators
                            .get(&req.space_id)
                            .filter(|c| c.valid(app, &s.model, meta, &team))
                            .ok_or("stale_context")?;
                        let stop = c
                            .stops
                            .get(id)
                            .filter(|p| p.until > clock())
                            .ok_or("expired")?;
                        let run = host
                            .live
                            .get(&stop.run)
                            .filter(|r| stop.matches(r, &session, c.pty))
                            .ok_or("stale_context")?;
                        (stop.run.clone(), run.pty, run.pane)
                    };
                    let target = app.state::<PtyState>();
                    if target.pane_target(pane, Some(pty)).is_none() {
                        return Err("stale_context".into());
                    }
                    if *allow {
                        crate::modules::pty::worker::stop(app, &target, pty)?;
                        let _ = host.registry.record_exit(&view, &run_id, &pty.to_string());
                        host.leave(&run_id, Some("stopped"));
                    }
                    host.coordinators
                        .get_mut(&req.space_id)
                        .ok_or("stale_context")?
                        .stops
                        .remove(id);
                    response = host.snapshot(&view);
                }
                Action::BindCoordinator { pane, enable } => {
                    if !manage {
                        return Err("permission denied".into());
                    }
                    let team = super::team_store::load(&team_path)?;
                    match pane {
                        Some(pane) => {
                            if !team.mcp && !*enable {
                                return Err("MCP disabled".into());
                            }
                            let target = app
                                .state::<PtyState>()
                                .pane_target(*pane, None)
                                .ok_or("no_context")?;
                            let settings = agent_settings(app);
                            let text = coordinator::adopt(coordinator::Adopt {
                                state: s,
                                space_id: &req.space_id,
                                team_path: &team_path,
                                host: &mut host,
                                meta,
                                pane: *pane,
                                target: &target,
                                enable: *enable,
                                freebuff: app.state::<PtyState>().runs_freebuff(target.pty_id),
                                settings: &settings,
                                cli,
                            })?;
                            let tab_id = host.coordinators.get(&req.space_id).map(|c| c.tab);
                            response = host.snapshot(&view);
                            if let Some(text) = text {
                                response["startText"] = json!(text);
                                if let Some(tab) = tab_id {
                                    response["tabId"] = json!(tab);
                                }
                            }
                        }
                        None => {
                            host.unbind(&req.space_id, manage, team.mcp)?;
                            response = host.snapshot(&view);
                        }
                    }
                }
                Action::StartCoordinator {
                    request_id,
                    provider,
                    command,
                    resume,
                } => {
                    let settings = agent_settings(app);
                    let registry = app.state::<workspace::WorkspaceRegistry>();
                    let ptys = app.state::<PtyState>();
                    let stream = app.state::<StateStream>();
                    let spawn = |window: &str, tab: u32, leaf: u32, root: &std::path::Path, launch: &crate::modules::agent_adapters::Launch| {
                        crate::modules::pty::worker::spawn_worker(
                            app, window, tab, leaf, root, launch,
                        )
                    };
                    let record_target = |target: &Target| ptys.record_workspace_target(target.clone());
                    let rollback = |pty: u32, target: Option<&Target>| {
                        crate::modules::pty::worker::rollback(&ptys, pty, target);
                    };
                    let pane_present = |pane: u32, pty: u32| {
                        ptys.pane_target(pane, Some(pty)).is_some()
                    };
                    let authorized = |path: &std::path::Path| registry.is_authorized(path);
                    response = coordinator::start_run(coordinator::Start {
                        state: s,
                        service: &service,
                        stream: &stream,
                        meta,
                        space_id: &req.space_id,
                        root,
                        team_path: &team_path,
                        host: &mut host,
                        view: &view,
                        caller_session: &session,
                        settings: &settings,
                        manage,
                        permissions,
                        request_id,
                        provider,
                        command,
                        resume: *resume,
                        cli,
                        brief: &|pty, text| {
                            type_coordinator_brief(app, &req.space_id, pty, text.to_owned())
                        },
                        deps: coordinator::Deps {
                            spawn: &spawn,
                            record_target: &record_target,
                            rollback: &rollback,
                            pane_present: &pane_present,
                            authorized: &authorized,
                        },
                    })?;
                }
                Action::StopCoordinator { tab_id } => {
                    let ptys = app.state::<PtyState>();
                    let pane_present = |pane: u32, pty: u32| {
                        ptys.pane_target(pane, Some(pty)).is_some()
                    };
                    let stop_pty = |pty: u32| crate::modules::pty::worker::stop(app, &ptys, pty);
                    coordinator::stop(coordinator::Stops {
                        state: s,
                        space_id: &req.space_id,
                        host: &mut host,
                        tab_id: *tab_id,
                        manage,
                        permissions,
                        pane_present: &pane_present,
                        stop_pty: &stop_pty,
                    })?;
                    host.coordinator_ended(&req.space_id, clock());
                    response = host.snapshot(&view);
                }
                Action::ClaimProposals { ids } => {
                    if !permissions.allows(Permission::Assign) || !permissions.allows(Permission::Approve) {
                        return Err("permission denied".into());
                    }
                    let team = super::team_store::load(&team_path)?;
                    let c = host
                        .coordinators
                        .get_mut(&req.space_id)
                        .filter(|c| c.valid(app, &s.model, meta, &team))
                        .ok_or("stale_context")?;
                    let settings = agent_settings(app);
                    response["members"] = json!(c
                        .claim(ids, &team, clock())?
                        .iter()
                        .map(|m| delegation::with_command(m, &settings))
                        .collect::<Vec<_>>());
                }
                Action::DeclineProposals { ids } => {
                    if !permissions.allows(Permission::Assign)
                        || !permissions.allows(Permission::Approve)
                    {
                        return Err("permission denied".into());
                    }
                    let team = super::team_store::load(&team_path)?;
                    let c = host
                        .coordinators
                        .get_mut(&req.space_id)
                        .filter(|c| c.valid(app, &s.model, meta, &team))
                        .ok_or("stale_context")?;
                    let declined = c.decline(ids, &team, clock(), permissions)?;
                    let now = clock();
                    host.tasklists.mark_declined(&req.space_id, &declined, now);
                    response = host.snapshot(&view);
                }
                Action::ClearTasks => {
                    host.clear_tasks(&req.space_id, permissions)?;
                    response = host.snapshot(&view);
                }
                Action::SetTaskStatus {
                    task,
                    revision,
                    status,
                    stop_worker,
                } => {
                    let parsed =
                        super::task_list::Status::parse(status).ok_or("invalid_params")?;
                    let stop = |run: &Live| -> Result<(), String> {
                        let target = app.state::<PtyState>();
                        if target.pane_target(run.pane, Some(run.pty)).is_none() {
                            return Err("stale_context".into());
                        }
                        crate::modules::pty::worker::stop(app, &target, run.pty)
                    };
                    host.set_task_status(
                        &view,
                        *task,
                        *revision,
                        parsed,
                        *stop_worker,
                        clock(),
                        stop,
                    )?;
                    response = host.snapshot(&view);
                }
                Action::AllowSession { ids, commands, at_once, total } => {
                    if !allow::may_allow(permissions) {
                        return Err("permission denied".into());
                    }
                    let team = super::team_store::load(&team_path)?;
                    let settings = agent_settings(app);
                    if team.approval_mode() != Approval::Ask {
                        return Err("invalid_params".into());
                    }
                    if !(1..=allow::MAX_AT_ONCE).contains(at_once)
                        || !(1..=allow::MAX_TOTAL).contains(total)
                    {
                        return Err("invalid_params".into());
                    }
                    let distinct: std::collections::HashSet<_> = ids.iter().collect();
                    if !(1..=MAX_BATCH_MEMBERS).contains(&ids.len())
                        || distinct.len() != ids.len()
                    {
                        return Err("invalid_params".into());
                    }
                    if ids.len() != commands.len() {
                        return Err("stale_context".into());
                    }
                    let (providers, replaced) = {
                        let c = host
                            .coordinators
                            .get_mut(&req.space_id)
                            .filter(|c| c.valid(app, &s.model, meta, &team))
                            .ok_or("stale_context")?;
                        let members = ids
                            .iter()
                            .map(|id| {
                                c.proposals
                                    .get(id)
                                    .filter(|p| p.current(&team, clock()))
                                    .and_then(|p| p.member.as_ref())
                                    .ok_or("expired")
                            })
                            .collect::<Result<Vec<_>, _>>()?;
                        let providers =
                            allow::allow_providers(ids, commands, &members, &settings)?;
                        (providers, c.allow.take())
                    };
                    if let Some(old) = replaced {
                        allow::log_allow_end(&req.space_id, old.id, "replaced");
                    }
                    host.allow_seq = host.allow_seq.saturating_add(1);
                    let allowance = allow::Allowance {
                        id: host.allow_seq,
                        providers,
                        team_revision: team.revision,
                        root: root.to_owned(),
                        at_once: *at_once,
                        total: *total,
                        used: 0,
                        active: 0,
                        caller: allow::CallerProof::of(caller),
                        session: session.clone(),
                        rights: permissions,
                    };
                    if let Some(c) = host.coordinators.get_mut(&req.space_id) {
                        c.allow = Some(allowance.clone());
                    }
                    allow::log_allow_start(&req.space_id, &allowance);
                    response = host.snapshot(&view);
                    response["allowed"] = allowance.json();
                }
                Action::EndAllow => {
                    host.end_allow(&req.space_id, permissions)?;
                    response = host.snapshot(&view);
                }
                Action::SetApproval { mode } => {
                    if !allow::may_set_approval(manage, permissions) {
                        return Err("permission denied".into());
                    }
                    let approval = Approval::parse(mode).ok_or("invalid_params")?;
                    if let Some(c) = host.coordinators.get_mut(&req.space_id) {
                        if let Some(allow) = c.allow.take() {
                            allow::log_allow_end(&req.space_id, allow.id, "approval_changed");
                        }
                    }
                    super::team_store::set_approval(&team_path, approval)?;
                    response = host.snapshot(&view);
                    response["approval"] = json!(approval.as_str());
                    if allow::may_set_approval(manage, permissions) {
                        response["canSetApproval"] = json!(true);
                    }
                }
                Action::Waiting => {
                    let viewer = Some((session.as_str(), permissions));
                    response = json!({"waiting":host.waiting(&req.space_id, viewer)});
                }
                Action::List => {
                    let team = super::team_store::load(&team_path)?;
                    let settings = agent_settings(app);
                    host.prune_allow(app, meta, &team, &settings, root, &req.space_id);
                    let ptys = app.state::<PtyState>();
                    let pane_present = |pane: u32, pty: u32| {
                        ptys.pane_target(pane, Some(pty)).is_some()
                    };
                    let extra = coordinator::list_extra(&coordinator::ListCtx {
                        host: &host,
                        space_id: &req.space_id,
                        team: &team,
                        settings: &settings,
                        model: &s.model,
                        meta,
                        root,
                        manage,
                        permissions,
                        pane_present: &pane_present,
                    });
                    if let Some(object) = extra.as_object() {
                        for (key, value) in object {
                            response[key] = value.clone();
                        }
                    }
                    response["canManage"] = json!(manage);
                    if let Some(c) = host.coordinators.get(&req.space_id).filter(|c| c.live) {
                        response["coordinatorName"] = json!(c.name);
                    }
                    if permissions.allows(Permission::Stop) {
                        if let Some(c) = host
                            .coordinators
                            .get(&req.space_id)
                            .filter(|c| c.valid(app, &s.model, meta, &team))
                        {
                            response["stops"]=json!(c.stops.iter().filter_map(|(id,p)|{
                                        let run=host.live.get(&p.run)?;
                                        (p.until>clock()&&p.matches(run,&session,c.pty)).then(||json!({"id":id,"tabName":run.name,"provider":run.provider,"runId":p.run}))
                                    }).collect::<Vec<_>>());
                        }
                    }
                    if manage || permissions.allows(Permission::Assign) {
                        response["mcp"] = json!(team.mcp);
                        if let Some(c) = host
                            .coordinators
                            .get(&req.space_id)
                            .filter(|c| c.valid(app, &s.model, meta, &team))
                        {
                            response["coordinator"] = json!(c.pane);
                            if permissions.allows(Permission::Assign)
                                && permissions.allows(Permission::Approve)
                            {
                                let place = continuation::Place {
                                    model: &s.model,
                                    space: &req.space_id,
                                    root,
                                    epoch: req.activation_epoch,
                                    coordinator: Some(c.pty),
                                };
                                response["proposals"] = json!(host.pending_view(
                                    &place,
                                    c,
                                    &team,
                                    &settings,
                                    clock(),
                                    cli
                                ));
                            }
                        }
                    }
                }
                Action::DiscoverSkills => {
                    if !manage {
                        return Err("permission denied".into());
                    }
                    response["discovered"] =
                        json!(super::skill_import::discover(std::path::Path::new(root))?);
                }
                Action::Settings | Action::SaveSettings { .. } => {
                    if !manage {
                        return Err("manage permission required".into());
                    }
                    let team = if let Action::SaveSettings { team } = &req.action {
                        // Only setApproval writes the approval mode.
                        let saved = super::team_store::save_settings(&team_path, team.clone())?;
                        host.settings_saved(&req.space_id, saved.mcp);
                        saved
                    } else {
                        super::team_store::load(&team_path)?
                    };
                    response["team"] = json!(team);
                }
                Action::StopRun { run_id, revision } => {
                    if !permissions.allows(Permission::Stop) {
                        return Err("permission denied".into());
                    }
                    let (pty, pane, tab) = {
                        let live = host
                            .live
                            .get(run_id)
                            .filter(|r| stoppable(r, &req.space_id, req.activation_epoch, *revision))
                            .ok_or("stale_context")?;
                        (live.pty, live.pane, live.tab)
                    };
                    let (terminal, meta) =
                        terminal_leaf(&s.model, tab, pane).ok_or("stale_context")?;
                    if terminal.private || meta.id != req.space_id {
                        return Err("stale_context".into());
                    }
                    let target = app.state::<PtyState>();
                    if target.pane_target(pane, Some(pty)).is_none() {
                        return Err("stale_context".into());
                    }
                    crate::modules::pty::worker::stop(app, &target, pty)?;
                    let _ = host.registry.record_exit(&view, run_id, &pty.to_string());
                    host.leave(run_id, Some(tasks::STOPPED_BY_PERSON));
                    response = host.snapshot(&view);
                }
                Action::DismissBrief { run_id, revision } => {
                    if !permissions.allows(Permission::Assign) {
                        return Err("permission denied".into());
                    }
                    host.dismiss_brief(&view, run_id, *revision)?;
                    response = host.snapshot(&view);
                }
                Action::SendMessage {
                    run_id,
                    revision,
                    request_id,
                    message,
                    artifact,
                } => {
                    if !permissions.allows(Permission::Assign) {
                        return Err("permission denied".into());
                    }
                    let (artifact_root, (tab, pane, pty)) = {
                        let live = host
                            .live
                            .get(run_id)
                            .filter(|r| stoppable(r, &req.space_id, req.activation_epoch, *revision))
                            .ok_or("stale_context")?;
                        let root = match artifact.as_deref() {
                            Some(path) => Some(confine_to_root(
                                meta.root.as_deref().unwrap_or_default(),
                                path,
                            )?),
                            None => None,
                        };
                        (root, (live.tab, live.pane, live.pty))
                    };
                    visible_leaf(app, &s.model, &req.space_id, tab, pane, pty)?;
                    let run = host.live.get_mut(run_id).ok_or("stale_context")?;
                    if run.complete {
                        return Err("stale_context".into());
                    }
                    let (root, relative) = match &artifact_root {
                        Some((base, rel)) => (Some(base.as_str()), Some(rel.as_str())),
                        None => (None, None),
                    };
                    run.inbox
                        .send("user", run_id, request_id, message, root, relative)
                        .map_err(failure)?;
                    let answered = run.answered();
                    if answered {
                        host.tasks.touch(&req.space_id);
                    }
                    response = host.snapshot(&view);
                }
                Action::ResolveArtifact {
                    run_id,
                    revision,
                    artifact,
                } => {
                    // An ended run has no terminal left to compare.
                    if let Some(run) = host.live.get(run_id) {
                        if !stoppable(run, &req.space_id, req.activation_epoch, *revision) {
                            return Err("stale_context".into());
                        }
                        visible_leaf(app, &s.model, &req.space_id, run.tab, run.pane, run.pty)?;
                    }
                    response["path"] =
                        json!(host.reported_file(&req.space_id, root, run_id, artifact)?);
                }
                Action::Takeover { run_id, revision } => {
                    host.take_over(&view, run_id, *revision)?;
                    response = host.snapshot(&view);
                }
                Action::ReturnRun { run_id, revision } => {
                    host.return_run(&view, run_id, *revision)?;
                    response = host.snapshot(&view);
                }
                Action::Reserve {
                    request_id,
                    members,
                } => {
                    if !permissions.allows(Permission::Approve) || !permissions.allows(Permission::Assign) {
                        return Err("assign and approve required".into());
                    }
                    let settings = agent_settings(app);
                    let ptys = app.state::<PtyState>();
                    let reply = reserve_action(ReserveCall {
                        host: &mut host,
                        view: &view,
                        space_id: &req.space_id,
                        activation_epoch: req.activation_epoch,
                        request_id,
                        members,
                        caller,
                        session: &session,
                        root,
                        team_path: &team_path,
                        settings: &settings,
                        model: &s.model,
                        valid_coordinator: &|c, team| c.valid(app, &s.model, meta, team),
                        live_process: &|run| {
                            ptys.pane_target(run.pane, Some(run.pty)).is_some()
                        },
                        auto_start: auto,
                        cli,
                    })?;
                    response["members"] = json!(reply.members);
                    response["approvalId"] = json!(reply.approval_id);
                    response["briefs"] = json!(reply.briefs);
                }
                Action::Cancel {
                    request_id,
                    approval_id,
                } => {
                    let key = key(request_id)?;
                    if !host.tickets.contains_key(approval_id) {
                        return Err(host.missing_review(approval_id));
                    }
                    if !host
                        .tickets
                        .get(approval_id)
                        .is_some_and(|t| t.key == key && t.is_pending())
                    {
                        return Err("stale_context".into());
                    }
                    host.registry
                        .decide_approval(&view, approval_id, ApprovalDecision::Deny)
                        .map_err(failure)?;
                    host.tickets.remove(approval_id);
                }
                Action::Approve {
                    request_id,
                    approval_id,
                    members,
                } => {
                    if !permissions.allows(Permission::Assign) || !permissions.allows(Permission::Approve) {
                        return Err("permission denied".into());
                    }
                    let key = key(request_id)?;
                    let team = super::team_store::load(&team_path)?;
                    let valid = host
                        .coordinators
                        .get(&req.space_id)
                        .filter(|c| c.valid(app, &s.model, meta, &team));
                    if let Some(start) = auto {
                        delegation::auto_guard(start, &team, valid)?;
                    }
                    let coordinator = valid.map(|c| c.pty);
                    let scope = ReviewScope {
                        root,
                        session: &session,
                        epoch: req.activation_epoch,
                        coordinator,
                        cli,
                    };
                    let place = continuation::Place {
                        model: &s.model,
                        space: &req.space_id,
                        root,
                        epoch: req.activation_epoch,
                        coordinator,
                    };
                    let resumes = host.approval_resumes(approval_id, &place, members);
                    let Review { members: effective, launches, continues, tools: reach_tools, digest } =
                        review(&scope, &team, &agent_settings(app), members, &resumes)?;
                    let seats = host.seats(&place, members);
                    // A tab that a person began to use since the review stays theirs.
                    let reviewed = |i: usize| {
                        host.tickets.get(approval_id).is_none_or(|t| {
                            t.seats.get(i).and_then(Option::as_deref)
                                == seats[i].as_ref().map(|p| p.run.as_str())
                        })
                    };
                    let pending = host.tickets.get(approval_id).is_some_and(Ticket::is_pending);
                    if claimed.is_none()
                        && (pending && !(0..members.len()).all(reviewed) || i > 0 && !reviewed(i))
                    {
                        return Err("stale_context".into());
                    }
                    if auto.is_some_and(|s| s.allow_id.is_some()) {
                        let ptys = app.state::<PtyState>();
                        for (i, member) in members.iter().enumerate() {
                            if !host.ends_live(member, continues[i], seats[i].as_ref()) {
                                continue;
                            }
                            let Some(origin) = member.origin.as_deref() else {
                                continue;
                            };
                            if host.live.get(origin).is_some_and(|run| {
                                ptys.pane_target(run.pane, Some(run.pty)).is_some()
                            }) {
                                if let Some(t) = host.tickets.get_mut(approval_id) {
                                    t.abandon_approval();
                                }
                                return Err("stale_context".into());
                            }
                        }
                    }
                    let requested_members = members;
                    let members = &effective;
                    let first = i == 0 && claimed.is_none();
                    let person_start = auto.is_none();
                    let closed_at_review = host
                        .tickets
                        .get(approval_id)
                        .map(|ticket| ticket.task_closed.clone())
                        .unwrap_or_default();
                    let task_check = (|| -> Result<(), String> {
                        for member in members.iter().skip(i) {
                            host.tasklists.check_start_task(
                                &req.space_id,
                                member.task,
                                person_start,
                                Some(&closed_at_review),
                            )?;
                        }
                        if i == 0 {
                            let new_tasks = members
                                .iter()
                                .filter(|member| member.task.is_none())
                                .count();
                            host.tasklists.check_queue_room(&req.space_id, new_tasks)?;
                        }
                        Ok(())
                    })();
                    if let Err(error) = task_check {
                        if first {
                            if let Some(t) = host.tickets.get_mut(approval_id) {
                                t.abandon_approval();
                            }
                        }
                        return Err(error);
                    }
                    let ticket = host
                        .tickets
                        .get(approval_id)
                        .ok_or_else(|| host.missing_review(approval_id))?;
                    ticket.check_review(&key, &digest)?;
                    let batch = ticket.batch.clone();
                    // The second pass, after the old process ended, is already begun.
                    if first {
                        let committed = host
                            .tickets
                            .get_mut(approval_id)
                            .ok_or("stale_context")?
                            .begin_approval()?;
                        if committed {
                            replay = true;
                            return Ok(response);
                        }
                    }
                    // A tab that was closed while the old process ended is not reopened.
                    let seat = match &claimed {
                        Some(claimed) => claimed.seat.clone(),
                        None => seats[i].clone(),
                    }
                    .filter(|p| p.gives_tab(&s.model));
                    let prepared = (|| -> Result<super::worker_tabs::StagedTab, String> {
                        let member = batch.members.get(i).ok_or("missing member")?;
                        let staged = match &seat {
                            Some(p) => {
                                super::worker_tabs::again(&s.model, &req.space_id, p.tab, p.pane)?
                            }
                            None => super::worker_tabs::stage(
                                &s.model,
                                &req.space_id,
                                &member.tab_name,
                                Some(&member.provider),
                            )?,
                        };
                        if staged.root.canonicalize().ok().as_ref() != Some(&staged.root)
                            || !app
                                .state::<workspace::WorkspaceRegistry>()
                                .is_authorized(&staged.root)
                        {
                            return Err("workspace root is no longer authorized".into());
                        }
                        Ok(staged)
                    })();
                    let mut staged = match prepared {
                        Ok(staged) => staged,
                        Err(error) => {
                            if first {
                                if let Some(t) = host.tickets.get_mut(approval_id) {
                                    t.abandon_approval();
                                }
                            }
                            return Err(error);
                        }
                    };
                    if first {
                        if let Err(error) =
                            host.registry
                                .decide_approval(&view, approval_id, ApprovalDecision::Allow)
                        {
                            if let Some(t) = host.tickets.get_mut(approval_id) {
                                t.abandon_approval();
                            }
                            return Err(failure(error));
                        }
                    }
                    admitted = Some((approval_id.clone(), batch.batch_id.clone()));
                    let resume = resumes[i].as_deref();
                    let ends = host.ends_live(&members[i], continues[i], seat.as_ref());
                    if claimed.is_none() && (continues[i] || ends) {
                        let ptys = app.state::<PtyState>();
                        let stop = |pty| crate::modules::pty::worker::stop(app, &ptys, pty);
                        let (pty, ended) = if continues[i] {
                            host.claim(&view, &place, &members[i], resume, stop)?
                        } else {
                            let run = members[i].origin.as_deref().ok_or("stale_context")?;
                            host.vacate(&view, run, stop)?
                        };
                        claimed = Some(Claimed { pty, ended, seat });
                        return Ok(response);
                    }
                    // A live Freebuff keeps its terminal; the person pastes there.
                    let kept = seat.as_ref().filter(|p| p.freebuff);
                    let old = claimed
                        .as_ref()
                        .map(|c| c.pty)
                        .or(seat.as_ref().filter(|p| !p.freebuff).map(|p| p.pty));
                    let mut closed = Vec::new();
                    if let Some(old) = old {
                        if continues[i]
                            && resume.is_none_or(|id| continuation::open_elsewhere(&s.model, id, old))
                        {
                            return Err("stale_context".into());
                        }
                        // The old pane gives the session up, so its usage moves
                        // to the new run and no restart resumes it there.
                        closed = super::usage::replace_leaf_session(
                            &mut staged.model,
                            &s.path,
                            old,
                            None,
                            &host,
                            super::usage::change_time(),
                        )
                        .unwrap_or_default();
                        if seat.is_some() {
                            staged.renew()?;
                        }
                    }
                    let mut typing: Option<(String, u32, String)> = None;
                    let attempt = (|| -> Result<(), String> {
                        let member = batch.members.get(i).ok_or("missing member")?;
                        let start = host
                            .registry
                            .begin_member(&view, &batch.batch_id, &member.member_id, |m| {
                                m.fingerprint == member.fingerprint
                            })
                            .map_err(failure)?;
                        let started = clock();
                        let spawn = match kept {
                            Some(p) => Ok((p.pty, p.talk.process())),
                            None => crate::modules::pty::worker::spawn_worker(
                                app,
                                meta.terminal_window(),
                                staged.tab,
                                staged.leaf,
                                &staged.root,
                                &launches[i],
                            ),
                        };
                        let rollback = |pty: u32, target: Option<&Target>| {
                            if kept.is_none() {
                                let ptys = app.state::<PtyState>();
                                crate::modules::pty::worker::rollback(&ptys, pty, target);
                            }
                        };
                        let (spawn, ended) = match spawn {
                            Ok((pty, ended)) => (Ok(pty), ended),
                            Err(error) => (Err(error), Default::default()),
                        };
                        let outcome = match &spawn {
                            Ok(pty) => SpawnOutcome::Started(SpawnBinding {
                                pane_id: staged.leaf.to_string(),
                                pty_instance_id: pty.to_string(),
                                pty_generation: u64::from(*pty),
                                boot_id: Some(req.boot_id.clone()),
                                provider_session_id: None,
                            }),
                            Err(_) => SpawnOutcome::Failed,
                        };
                        let recorded =
                            host.registry
                                .finish_spawn(&view, &batch.batch_id, &member.member_id, outcome);
                        let pty = match (spawn, recorded) {
                            (Ok(pty), Ok(record)) if record.status == MemberStatus::Started => pty,
                            (Ok(pty), other) => {
                                rollback(pty, None);
                                return Err(match other {
                                    Ok(_) => "spawn_not_recorded".into(),
                                    Err(error) => failure(error),
                                });
                            }
                            (Err(error), _) => return Err(error),
                        };
                        // Publish a bound pane so a renderer attaches instead of opening a second shell.
                        let ptys = app.state::<PtyState>();
                        let target = match super::worker_tabs::bind(&mut staged, &req.space_id, pty)
                            .and_then(|target| {
                                ptys.record_workspace_target(target.clone())?;
                                Ok(target)
                            }) {
                            Ok(target) => target,
                            Err(error) => {
                                let _ = host
                                    .registry
                                    .record_exit(&view, &start.run_id, &pty.to_string());
                                rollback(pty, None);
                                return Err(error);
                            }
                        };
                        let before = view_bytes(&s.model);
                        let original = std::mem::replace(&mut s.model, staged.model);
                        let run_title = members[i]
                            .title
                            .clone()
                            .unwrap_or_else(|| member.tab_name.clone());
                        host.live.insert(
                            start.run_id.clone(),
                            Live {
                                inbox: mailbox::Mailbox::default(),
                                provider: members[i].provider.clone(),
                                model: members[i].model.clone(),
                                title: run_title.clone(),
                                started_at: started,
                                updated_at: started,
                                report: None,
                                report_state: None,
                                artifact: None,
                                paste: (launches[i].manual || kept.is_some())
                                    .then(|| members[i].brief.clone()),
                                handed: None,
                                watched: false,
                                paste_state: (launches[i].auto && kept.is_none())
                                    .then_some("typing"),
                                coordinator,
                                owner_session: session.clone(),
                                role: members[i].role.clone(),
                                task_revision: 1,
                                complete: false,
                                talk: continuation::Talk::new(&staged.root.to_string_lossy(), ended)
                                    .run_by(&members[i].provider, &launches[i]),
                                hands: Default::default(),
                                continued: continues[i],
                                space: req.space_id.clone(),
                                tab: staged.tab,
                                pane: staged.leaf,
                                pty,
                                name: seat
                                    .as_ref()
                                    .map_or(&member.tab_name, |p| &p.name)
                                    .clone(),
                                revision: 1,
                                manual: false,
                                hidden: false,
                                ran: launches[i].ran(&members[i].brief),
                                taken_over: false,
                                epoch: req.activation_epoch,
                                allow_id: auto.and_then(|s| s.allow_id),
                                reach_tools: reach_tools.get(i).copied().unwrap_or(false),
                                reach_since: started,
                                seen_freebuff: kept.is_some(),
                            },
                        );
                        if let Err(error) = s.commit_publish(
                            &app.state::<StateStream>(),
                            std::slice::from_ref(&req.space_id),
                            &before,
                        ) {
                            s.model = original;
                            host.live.remove(&start.run_id);
                            let _ = host
                                .registry
                                .record_exit(&view, &start.run_id, &pty.to_string());
                            rollback(pty, Some(&target));
                            return Err(error);
                        }
                        if let Some(old) = kept {
                            let _ = host.registry.record_exit(&view, &old.run, &old.pty.to_string());
                            host.leave(&old.run, Some("done"));
                            host.tasks.keep_open(staged.leaf);
                        }
                        host.tasks.touch(&req.space_id);
                        host.tasklists.start_run(
                            &req.space_id,
                            members[i].task,
                            &start.run_id,
                            &run_title,
                            person_start,
                            clock(),
                        )?;
                        service.changed(s);
                        if let Some(c) = host.coordinators.get_mut(&req.space_id) {
                            c.claimed_started(&requested_members[i]);
                        }
                        if let Some(t) = host.tickets.get_mut(approval_id) {
                            t.commit_member(i + 1 == count);
                        }
                        if launches[i].auto && kept.is_none() {
                            typing = Some((start.run_id.clone(), pty, members[i].brief.clone()));
                        }
                        Ok(())
                    })();
                    attempt?;
                    if let Some((run_id, pty, text)) = typing {
                        if !type_worker_brief(app, &req.space_id, &run_id, pty, text) {
                            host.worker_typed(&req.space_id, &run_id, pty, TypeBrief::Stopped);
                        }
                    }
                    claimed = None;
                    super::usage::record_changes(closed);
                    response = host.snapshot(&view);
                }
            }
            Ok(response)
            })();
            pending_writes = host.take_task_writes();
            drop(host);
            outcome
        });
        tasks::flush_after_lock(state.inner(), pending_writes);
        drop(flush);
        // Wait without any lock, then admit the same member again.
        let admission = admission.and_then(|value| match &claimed {
            Some(c) if !c.ended.wait(continuation::END_TIMEOUT) => {
                Err(continuation::STILL_RUNNING.to_owned())
            }
            _ => Ok(value),
        });
        result = match admission {
            Ok(value) => value,
            Err(error) => {
                if let Some((ticket, batch)) = admitted {
                    let mut host = state.lock().map_err(|_| "worker registry unavailable")?;
                    host.registry.abandon_batch(&batch);
                    if let Some(t) = host.tickets.get_mut(&ticket) {
                        t.fail_approval(i);
                    }
                }
                return Err(error);
            }
        };
        if replay {
            break;
        }
        if claimed.is_none() {
            i += 1;
        }
    }
    Ok(result)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use tyller_state::workspace::TabEdge;

    pub(in super::super) fn start_run(workers: &mut Workers, space: &str, id: &str, pty: u32) {
        let run = Live { pty, name: id.into(), coordinator: Some(2), ..live(space) };
        workers.live.insert(id.into(), run);
    }

    pub(in super::super) fn exit_run(workers: &mut Workers, id: &str) {
        workers.retire(id);
    }

    pub(super) fn ticket() -> Ticket {
        Ticket {
            space: "space".into(),
            owner: "main".into(),
            batch: ReservedBatch {
                batch_id: "batch".into(),
                approval_id: "approval".into(),
                members: vec![ReservedMember {
                    member_id: "member".into(),
                    tab_name: "tab".into(),
                    provider: "claude".into(),
                    fingerprint: "fp".into(),
                    task_id: "task".into(),
                    attempt_id: "attempt".into(),
                    run_id: "run".into(),
                    status: MemberStatus::Reserved,
                }],
            },
            key: "key".into(),
            digest: "digest".into(),
            deadline: 0,
            state: TicketState::Pending,
            resumes: Vec::new(),
            seats: Vec::new(),
            task_closed: Vec::new(),
        }
    }


    #[test]
    fn every_way_out_of_live_records_a_task_state_once() {
        let mut workers = Workers::default();
        let mut done = live("space");
        done.title = "Fix the import".into();
        done.set_report_state("finished", None, None);
        workers.live.insert("done".into(), done);
        workers.leave("done", None);
        assert!(!workers.live.contains_key("done"));

        let mut ended = live("space");
        ended.title = "No report".into();
        workers.live.insert("ended".into(), ended);
        workers.leave("ended", None);

        let mut stopped = live("space");
        stopped.title = "Stopped".into();
        stopped.set_report_state("half", None, None);
        workers.live.insert("stopped".into(), stopped);
        workers.leave("stopped", Some("stopped"));

        let mut failed = live("space");
        failed.title = "Failed".into();
        failed.set_report_state("boom", None, Some("failed"));
        workers.live.insert("failed".into(), failed);
        workers.leave("failed", None);

        let finished = workers.tasks.finished("space");
        let state = |id: &str| {
            finished.iter().find(|t| t.task_id == id).map(|t| t.state.clone())
        };
        assert_eq!(state("done").as_deref(), Some("done"));
        assert_eq!(state("ended").as_deref(), Some("ended"));
        assert_eq!(state("stopped").as_deref(), Some("stopped"));
        assert_eq!(state("failed").as_deref(), Some("failed"));
        assert_eq!(finished[0].task_id, "failed", "newest first");
        assert!(finished.iter().all(|t| t.title != "tab" && !t.title.is_empty()));
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let snapshot = workers.snapshot(&host_view(&scope));
        assert_eq!(snapshot["runs"].as_array().unwrap().len(), 0);
        assert_eq!(snapshot["finished"].as_array().unwrap().len(), 4);
    }

    #[test]
    fn finished_tasks_keep_the_newest_fifty() {
        let mut workers = Workers::default();
        for i in 0..51 {
            let run = Live { name: format!("w{i}"), title: format!("t{i}"), ..live("space") };
            workers.live.insert(format!("r{i}"), run);
            workers.leave(&format!("r{i}"), None);
        }
        let finished = workers.tasks.finished("space");
        assert_eq!(finished.len(), 50);
        assert_eq!(finished[0].task_id, "r50");
        assert!(!finished.iter().any(|t| t.task_id == "r0"));
        assert!(finished.iter().any(|t| t.task_id == "r1"));
    }

    #[test]
    fn after_a_reload_a_running_task_is_unknown_and_nothing_starts() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let path = super::super::team_store::tasks_path(&workspace, "space", "/root").unwrap();
        let mut workers = Workers::default();
        workers.tasks.ensure("space", path.clone());
        let run = Live {
            title: "Long task".into(),
            started_at: 12,
            updated_at: 34,
            ..live("space")
        };
        workers.live.insert("run".into(), run);
        workers.tasks.touch("space");
        let writes = workers.take_task_writes();
        assert_eq!(writes.len(), 1);
        tasks::flush(writes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        let mut reloaded = Workers::default();
        reloaded.tasks.ensure("space", path);
        let finished = reloaded.tasks.finished("space");
        assert_eq!(finished.len(), 1);
        assert_eq!(
            (&finished[0].task_id, &finished[0].title, &finished[0].state),
            (&"run".to_string(), &"Long task".to_string(), &"unknown".to_string())
        );
        assert_eq!((finished[0].started_at, finished[0].ended_at), (12, 34));
        assert!(reloaded.live.is_empty() && reloaded.coordinators.is_empty());
        assert!(reloaded.tickets.is_empty());
    }

    #[test]
    fn the_task_file_holds_no_brief_messages_session_id_or_command() {
        let dir = tempfile::tempdir().unwrap();
        let path = super::super::team_store::tasks_path(
            &dir.path().join("workspace.json"),
            "space",
            "/root",
        )
        .unwrap();
        let mut workers = Workers::default();
        workers.tasks.ensure("space", path.clone());
        let mut run = live("space");
        run.title = "Visible title".into();
        run.paste = Some("SECRET BRIEF TEXT".into());
        run.talk.seen("SESSION-SECRET-ID");
        run.inbox
            .send("user", "run", "req", "SECRET MESSAGE", None, None)
            .unwrap();
        workers.live.insert("run".into(), run);
        workers.tasks.touch("space");
        let writes = workers.take_task_writes();
        let text = String::from_utf8(writes[0].1.clone()).unwrap();
        for secret in ["SECRET BRIEF TEXT", "SESSION-SECRET-ID", "SECRET MESSAGE"] {
            assert!(!text.contains(secret), "{secret}");
        }
        for field in ["brief", "messages", "command", "session", "env"] {
            assert!(!text.contains(field), "{field}");
        }
        assert!(text.contains("Visible title"));

        workers.leave("run", None);
        assert!(workers.tasks.finished("space")[0].state == "ended");
    }

    #[test]
    fn a_damaged_or_oversized_task_file_is_empty_and_left_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let path = super::super::team_store::tasks_path(
            &dir.path().join("workspace.json"),
            "space",
            "/root",
        )
        .unwrap();
        for bytes in [
            b"not json".to_vec(),
            vec![b'x'; 256 * 1024 + 1],
            b"{\"tasks\":[{\"taskId\":1}]}".to_vec(),
        ] {
            std::fs::write(&path, &bytes).unwrap();
            let mut workers = Workers::default();
            workers.tasks.ensure("space", path.clone());
            assert!(workers.tasks.finished("space").is_empty());
            assert_eq!(std::fs::read(&path).unwrap(), bytes, "must stay as it was");
        }
    }

    #[test]
    fn another_space_sees_no_finished_tasks() {
        let run = live("a");
        let workspace = std::path::Path::new("/tmp/workspace.json");
        assert_ne!(
            super::super::team_store::tasks_path(workspace, "a", "/root").unwrap(),
            super::super::team_store::tasks_path(workspace, "b", "/root").unwrap()
        );
        let mut workers = Workers::default();
        workers.tasks.finish("a", tasks::Task::finished("r", &run, "done", 1));
        assert_eq!(workers.tasks.finished("a").len(), 1);
        assert!(workers.tasks.finished("b").is_empty());
        let scope = SpaceScope::new("boot", "b", "sess").unwrap();
        let snapshot = workers.snapshot(&host_view(&scope));
        assert!(snapshot["finished"].as_array().unwrap().is_empty());
        assert!(snapshot["runs"].as_array().unwrap().is_empty());
    }

    #[test]
    fn clear_tasks_refuses_without_assign_and_empties_finished() {
        let run = live("space");
        let mut workers = Workers::default();
        workers.tasks.finish("space", tasks::Task::finished("r", &run, "done", 1));
        assert_eq!(
            workers.clear_tasks("space", Permissions::none()).unwrap_err(),
            "permission denied"
        );
        assert_eq!(workers.tasks.finished("space").len(), 1);
        workers
            .clear_tasks("space", Permissions::none().allow(Permission::Assign))
            .unwrap();
        assert!(workers.tasks.finished("space").is_empty());
    }

    #[test]
    fn a_question_report_raises_waiting_and_a_progress_report_clears_it() {
        let mut workers = Workers::default();
        let mut run = live("space");
        run.coordinator = Some(2);
        run.title = "Ask".into();
        run.started_at = 100;
        run.set_report_state("need a choice", None, Some("question"));
        let task = workers.tasklists.create("space", "Ask", "", 100).unwrap();
        workers
            .tasklists
            .start_run("space", Some(task.id), "q", "Ask", false, 100)
            .unwrap();
        workers.live.insert("q".into(), run);
        workers
            .coordinators
            .insert("space".into(), delegation::tests::coordinator(5, true, 2));
        let assign = Permissions::none().allow(Permission::Assign);
        assert_eq!(workers.waiting("space", Some(("s", assign))), 1);
        assert_eq!(workers.waiting("space", Some(("s", Permissions::none()))), 0);
        let scope = SpaceScope::new("boot", "space", "s").unwrap();
        let row = |w: &Workers| w.snapshot(&host_view(&scope))["runs"][0].clone();
        let shown = row(&workers);
        assert_eq!(shown["status"], "question");
        assert_eq!(shown["title"], "Ask");
        assert_eq!(shown["startedAt"], 100);
        assert!(shown["updatedAt"].as_u64().is_some());
        assert!(workers.live.get_mut("q").unwrap().answered());
        assert_eq!(row(&workers)["status"], "reported");
        assert_eq!(workers.waiting("space", Some(("s", assign))), 0);

        workers.live.get_mut("q").unwrap().set_report_state("failed", None, Some("failed"));
        assert_eq!(row(&workers)["status"], "failed");
        workers.live.get_mut("q").unwrap().set_report_state("working", None, None);
        assert_eq!(row(&workers)["status"], "reported");
        assert_eq!(workers.waiting("space", Some(("s", assign))), 0);
    }

    #[test]
    fn committed_replay_only_after_last_member_publishes() {
        let mut ticket = ticket();
        assert_eq!(ticket.begin_approval(), Ok(false));
        assert_eq!(
            ticket.begin_approval(),
            Err("approval_in_flight".into()),
            "a concurrent retry must fail while members are starting"
        );
        ticket.commit_member(false);
        assert_eq!(
            ticket.begin_approval(),
            Err("approval_in_flight".into()),
            "a partial batch that published only one member is not a replay"
        );
        ticket.commit_member(true);
        assert_eq!(ticket.begin_approval(), Ok(true));
    }

    #[test]
    fn a_command_changed_after_the_review_refuses_the_approval() {
        use super::super::worker_request::{tests::settings, Member};
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: None,
            cli: None,
        };
        let members = [Member {
            provider: "codex".into(),
            tab_name: "a".into(),
            brief: "b".into(),
            ..Default::default()
        }];
        let digest = |args: &str| {
            review(&scope, &Default::default(), &settings(args), &members, &[]).unwrap().digest
        };
        let ticket = Ticket { digest: digest("--safe"), ..ticket() };
        assert_eq!(ticket.check_review("key", &digest("--safe")), Ok(()));
        for (key, args) in [("key", "--yolo"), ("other", "--safe")] {
            assert_eq!(ticket.check_review(key, &digest(args)), Err("stale_context".into()));
        }
    }

    #[test]
    fn requests_are_refused_while_off_and_after_off_and_on() {
        let mut model = Workspace::new();
        let create = WorkspaceCommand::CreateSpace {
            name: "A".into(),
            root: None,
            env: WorkspaceEnv::default(),
        };
        model.apply(create, 1.).unwrap();
        let toggle = |model: &mut Workspace, enabled| {
            let meta = &model.spaces()[0].meta;
            let (space_id, now) = (meta.id.clone(), meta.orchestration.unwrap_or_default());
            let command = WorkspaceCommand::SetOrchestration {
                space_id,
                enabled,
                expected_revision: now.revision,
                activation_epoch: now.activation_epoch,
            };
            model.apply(command, 2.).unwrap();
            let meta = &model.spaces()[0].meta;
            u64::from(meta.orchestration.unwrap().activation_epoch)
        };
        let check = |model: &Workspace, epoch| check_enabled(&model.spaces()[0].meta, epoch);
        assert_eq!(check(&model, 0), Err("orchestration_disabled".into()));
        let first = toggle(&mut model, true);
        assert_eq!(check(&model, first), Ok(()));
        let off = toggle(&mut model, false);
        assert_eq!(check(&model, off), Err("orchestration_disabled".into()));
        let second = toggle(&mut model, true);
        assert_eq!(check(&model, first), Err("stale_context".into()));
        assert_eq!(check(&model, second), Ok(()));
    }

    #[test]
    fn nothing_starts_without_an_approval() {
        let mut workers = Workers::default();
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let batch = reserve(&mut workers, &scope, "req", &["a"]).unwrap();
        let member = &batch.members[0].member_id;
        let begin = |workers: &mut Workers| {
            let view = host_view(&scope);
            workers.registry.begin_member(&view, &batch.batch_id, member, |_| true).map(|_| ())
        };
        assert_eq!(begin(&mut workers), Err(RegistryError::ApprovalRequired));
        let mut no_approve = host_view(&scope);
        no_approve.permissions = Permissions::none().allow(Permission::Assign);
        assert!(workers
            .registry
            .decide_approval(&no_approve, &batch.approval_id, ApprovalDecision::Allow)
            .is_err());
        assert_eq!(begin(&mut workers), Err(RegistryError::ApprovalRequired));
    }

    #[test]
    fn partial_approval_retry_fails_explicitly() {
        let mut ticket = ticket();
        assert_eq!(ticket.begin_approval(), Ok(false));
        ticket.commit_member(false);
        ticket.fail_approval(1);
        assert_eq!(ticket.begin_approval(), Err("partial_approval".into()));
        assert!(!ticket.is_pending());
    }

    #[test]
    fn worker_row_reach_is_waiting_missing_connected_and_absent_for_cli_only() {
        let mut host = Workers::default();
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let view = host_view(&scope);
        let now = clock();
        let started = now.saturating_sub(1_000);
        let mut run = live("space");
        run.pty = 21;
        run.started_at = started;
        run.reach_since = started;
        run.reach_tools = true;
        host.live.insert("w".into(), run);
        let row = |host: &Workers| host.snapshot(&view)["runs"][0].clone();
        assert_eq!(row(&host)["reach"], "waiting");
        host.contacts.insert(21, now);
        assert_eq!(row(&host)["reach"], "connected");
        host.contacts.clear();
        {
            let run = host.live.get_mut("w").unwrap();
            run.started_at = now.saturating_sub(REACH_WAIT_MS + 1);
            run.reach_since = run.started_at;
        }
        assert_eq!(row(&host)["reach"], "missing");
        host.live.get_mut("w").unwrap().reach_tools = false;
        assert!(row(&host).get("reach").is_none(), "a CLI-only agent may stay silent");
        host.contacts.insert(21, now);
        assert_eq!(row(&host)["reach"], "connected");
    }

    #[test]
    fn a_contact_from_before_a_takeover_or_another_pty_does_not_count() {
        let contacts = HashMap::from([(30, 5_000)]);
        assert_eq!(
            reach_label(true, 4_000, contacts.get(&30).copied(), None, 6_000),
            Some("connected")
        );
        assert_eq!(
            reach_label(true, 9_000, contacts.get(&30).copied(), None, 10_000),
            Some("waiting"),
            "a contact before the takeover or bind time does not count"
        );
        assert_eq!(
            reach_label(true, 1_000, contacts.get(&31).copied(), None, 2_000),
            Some("waiting"),
            "another pty in the same pane never inherits a contact"
        );
        assert_eq!(
            reach_label(true, 1_000, None, Some(5_000), 6_000),
            Some("stopped_early")
        );
        assert_eq!(reach_label(true, 1_000, None, Some(20_000), 21_000), None);
        assert_eq!(reach_label(false, 1_000, None, Some(2_000), 3_000), None);
        assert_eq!(
            reach_label(false, 1_000, Some(1_000), None, 3_000),
            Some("connected")
        );
    }

    #[test]
    fn a_worker_that_ends_right_after_its_start_leaves_the_command_that_ran() {
        let note = |ran: &str, age: u64, state: Option<&'static str>| {
            let mut host = Workers::default();
            let dir = tempfile::tempdir().unwrap();
            host.ensure_tasklist("space", dir.path().join("tasks.json"));
            let now = clock();
            let id = host.tasklists.start_run("space", None, "w", "tab", true, now).unwrap();
            let mut run = live("space");
            run.started_at = now.saturating_sub(age);
            run.ran = ran.into();
            host.live.insert("w".into(), run);
            host.leave("w", state);
            host.tasklists.task("space", id).unwrap().note.clone()
        };
        assert_eq!(note("/bin/mine -x", 0, None), "Ended right after its start. It ran: /bin/mine -x");
        assert_eq!(note("/bin/mine -x", REACH_EARLY_MS + 5_000, None), "Result unknown");
        assert_eq!(note("/bin/mine -x", 0, Some(tasks::STOPPED_BY_PERSON)), "Stopped");
        let person = "Freebuff ended without a report. Check what it changed, or start it again.";
        let ran = "/bin/freebuff-auth run auto";
        assert_eq!(
            note(ran, 0, None),
            format!("{person} Ended right after its start. It ran: {ran}"),
        );
        assert_eq!(note(ran, REACH_EARLY_MS + 5_000, None), person);
        assert_eq!(note(ran, 0, Some("stopped")), "Stopped by the coordinator");
    }

    #[test]
    fn a_worker_that_exits_within_10s_without_contact_is_stopped_early() {
        let mut host = Workers::default();
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let view = host_view(&scope);
        let now = clock();
        let mut run = live("space");
        run.reach_tools = true;
        run.started_at = now;
        run.reach_since = now;
        host.live.insert("short".into(), run);
        host.leave("short", None);
        let finished = host.snapshot(&view)["finished"][0].clone();
        assert_eq!(finished["reach"], "stopped_early");

        let now = clock();
        let mut late = live("space");
        late.reach_tools = true;
        late.started_at = now.saturating_sub(REACH_EARLY_MS + 1_000);
        late.reach_since = late.started_at;
        host.live.insert("late".into(), late);
        host.leave("late", None);
        let finished = host.snapshot(&view)["finished"][0].clone();
        assert!(finished.get("reach").is_none());
    }

    #[test]
    fn the_topic_is_woken_on_first_contact_and_after_a_takeover_only() {
        let mut host = Workers::default();
        let mut run = live("space");
        run.pty = 21;
        run.started_at = 1_000;
        run.reach_since = 1_000;
        run.reach_tools = true;
        host.live.insert("w".into(), run);
        assert!(!host.sync_contacts(HashMap::from([(21, 500)]), 21));
        assert!(host.sync_contacts(HashMap::from([(21, 1_000)]), 21));
        assert!(!host.sync_contacts(HashMap::from([(21, 2_000)]), 21));
        host.live.get_mut("w").unwrap().reach_since = 3_000;
        assert!(host.sync_contacts(HashMap::from([(21, 3_100)]), 21));
        assert!(!host.sync_contacts(HashMap::from([(22, 3_200)]), 22));
    }

    #[test]
    fn failed_first_launch_is_not_a_partial_batch() {
        let mut ticket = ticket();
        assert_eq!(ticket.begin_approval(), Ok(false));
        ticket.fail_approval(0);
        assert_eq!(ticket.begin_approval(), Err("launch_failed".into()));
    }
    #[test]
    fn pre_start_failure_restores_pending_for_retry() {
        let mut ticket = ticket();
        assert_eq!(ticket.begin_approval(), Ok(false));
        assert!(!ticket.is_pending());
        ticket.abandon_approval();
        assert!(ticket.is_pending());
        assert_eq!(ticket.begin_approval(), Ok(false));
    }

    pub(super) fn live(space: &str) -> Live {
        Live {
            inbox: Default::default(),
            provider: "codex".into(),
            model: None,
            title: "tab".into(),
            started_at: 0,
            updated_at: 0,
            owner_session: "sess".into(),
            coordinator: None,
            role: Some("worker".into()),
            report: None,
            report_state: None,
            artifact: None,
            paste: None,
            handed: None,
            watched: false,
            paste_state: None,
            task_revision: 0,
            complete: false,
            talk: Default::default(),
            hands: Default::default(),
            continued: false,
            space: space.into(),
            tab: 1,
            pane: 2,
            pty: 3,
            name: "tab".into(),
            revision: 4,
            manual: false,
            hidden: false,
            ran: "agent".into(),
            taken_over: false,
            epoch: 5,
            allow_id: None,
            reach_tools: false,
            reach_since: 0,
            seen_freebuff: false,
        }
    }

    #[test]
    fn enter_after_the_paste_hands_a_task_over_and_other_enters_do_not() {
        let brief = "Change the icon and report it with the command below.";
        let offered = || Live { paste: Some(brief.into()), updated_at: 100, ..live("space") };
        for (enter, text, why) in [
            (0, 0, "nobody typed"),
            (99, brief.len(), "before the task was offered"),
            (150, 1, "Freebuff's own start screen"),
            (150, brief.len() / 3, "a short text of the person"),
        ] {
            let mut run = offered();
            run.submitted((enter, text));
            assert_eq!(run_status(&run), "waiting_paste", "{why}");
        }
        let mut typing = Live { paste_state: Some("typing"), ..offered() };
        typing.submitted((150, brief.len()));
        assert_eq!(run_status(&typing), "waiting_paste", "Tyller's own result decides");

        let mut run = Live { provider: "freebuff".into(), ..offered() };
        run.submitted((150, brief.len() + 13));
        assert_eq!(run_status(&run), "running");
        let mut workers = Workers::default();
        workers.live.insert("r".into(), run);
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let row = |workers: &Workers, permissions| {
            workers.snapshot(&view_with(&scope, permissions))["runs"][0].clone()
        };
        let assign = Permissions::none().allow(Permission::Assign);
        let shown = row(&workers, assign);
        assert_eq!((&shown["brief"], &shown["byHand"]), (&json!(brief), &json!(true)));
        assert!(row(&workers, Permissions::none()).get("brief").is_none());
        let run = workers.live.get_mut("r").unwrap();
        run.called();
        assert!(run.handed.is_some(), "its first call keeps the text until a report");
        run.set_report_state("Which icon?", None, Some("question"));
        assert!(row(&workers, assign).get("brief").is_none());
    }

    /// Two spawned workers of one provider, bound to real staged tabs.
    pub(super) fn two_live_workers() -> (Workers, Workspace, SpaceScope, [String; 2]) {
        let mut model = Workspace::new();
        let root = std::env::current_dir().unwrap();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "A".into(),
                    root: Some(root.to_string_lossy().into_owned()),
                    env: WorkspaceEnv::default(),
                },
                1.,
            )
            .unwrap();
        let space = model.active_id().unwrap().to_owned();
        let scope = SpaceScope::new("boot", &space, "sess").unwrap();
        let mut workers = Workers::default();
        let batch = reserve(&mut workers, &scope, "req", &["alpha", "beta"]).unwrap();
        workers
            .registry
            .decide_approval(&host_view(&scope), &batch.approval_id, ApprovalDecision::Allow)
            .unwrap();
        let mut ids = Vec::new();
        for (pty, member) in (10..).zip(&batch.members) {
            let staged =
                super::super::worker_tabs::stage(&model, &space, &member.tab_name, Some("codex")).unwrap();
            workers
                .registry
                .begin_member(&host_view(&scope), &batch.batch_id, &member.member_id, |_| true)
                .unwrap();
            let record = workers
                .registry
                .finish_spawn(
                    &host_view(&scope),
                    &batch.batch_id,
                    &member.member_id,
                    SpawnOutcome::Started(SpawnBinding {
                        pane_id: staged.leaf.to_string(),
                        pty_instance_id: pty.to_string(),
                        pty_generation: u64::from(pty),
                        boot_id: None,
                        provider_session_id: None,
                    }),
                )
                .unwrap();
            let run_id = record.run_id.unwrap();
            workers.live.insert(
                run_id.clone(),
                Live {
                    tab: staged.tab,
                    pane: staged.leaf,
                    pty,
                    name: member.tab_name.clone(),
                    ..live(&space)
                },
            );
            model = staged.model;
            ids.push(run_id);
        }
        (workers, model, scope, ids.try_into().unwrap())
    }

    pub(super) fn host_view(scope: &SpaceScope) -> HostView<'_> {
        HostView {
            scope,
            enabled: true,
            activation_epoch: 5,
            permissions: Permissions::none()
                .allow(Permission::Assign)
                .allow(Permission::Approve),
            now_ms: 0,
        }
    }

    fn reserve(
        workers: &mut Workers,
        scope: &SpaceScope,
        key: &str,
        names: &[&str],
    ) -> Result<ReservedBatch, RegistryError> {
        workers.registry.reserve_batch(
            &host_view(scope),
            ReserveRequest {
                idempotency_key: key.into(),
                fingerprint: "digest".into(),
                deadline_ms: 100,
                members: names
                    .iter()
                    .map(|name| MemberSpec {
                        tab_name: (*name).into(),
                        provider: "codex".into(),
                        fingerprint: "brief".into(),
                        replaces: None,
                    })
                    .collect(),
            },
        )
    }

    #[test]
    fn saving_settings_voids_pending_reservations_and_keeps_runs() {
        let (mut workers, _, scope, [a, b]) = two_live_workers();
        let hold = |workers: &mut Workers, key: &str, space: &str| {
            let batch = reserve(workers, &scope, key, &["third", "fourth"]).unwrap();
            let id = batch.approval_id.clone();
            workers.tickets.insert(id.clone(), Ticket { space: space.into(), batch, ..ticket() });
            id
        };
        let old = hold(&mut workers, "old", &scope.space_id);
        assert_eq!(
            reserve(&mut workers, &scope, "full", &["fifth"]),
            Err(RegistryError::SlotLimit)
        );
        // The person's Approve names the limit, not just any conflict.
        assert_eq!(failure(RegistryError::SlotLimit), "limit_reached");
        workers.settings_saved("other", true);
        assert!(workers.tickets.contains_key(&old));
        workers.settings_saved(&scope.space_id, true);
        assert!(!workers.tickets.contains_key(&old));
        assert!(workers.live.contains_key(&a) && workers.live.contains_key(&b));
        // The slot is free again for a reservation under the new settings.
        hold(&mut workers, "new", &scope.space_id);
    }

    #[test]
    fn an_abandoned_review_frees_its_slots() {
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let names = ["a", "b", "c"];
        let held = || {
            let mut workers = Workers::default();
            let batch = reserve(&mut workers, &scope, "old", &names).unwrap();
            let id = batch.approval_id.clone();
            workers.tickets.insert(id.clone(), Ticket { batch, ..ticket() });
            assert!(reserve(&mut workers, &scope, "new", &names).is_err());
            (workers, id)
        };
        let again = |workers: &mut Workers, now_ms, activation_epoch| {
            let view = HostView { now_ms, activation_epoch, ..host_view(&scope) };
            workers.registry.observe_control(&view).unwrap();
            workers.registry.reserve_batch(&view, ReserveRequest {
                idempotency_key: "new".into(),
                fingerprint: "digest".into(),
                deadline_ms: now_ms + delegation::REVIEW_TTL_MS,
                members: names.map(|name| MemberSpec {
                    tab_name: name.into(),
                    provider: "codex".into(),
                    fingerprint: "brief".into(),
                    replaces: None,
                }).into(),
            })
        };

        // Expired: `reserve` sets a deadline of 100.
        let (mut workers, id) = held();
        assert!(again(&mut workers, 100, 5).is_err());
        assert_eq!(workers.missing_review(&id), "stale_context");
        again(&mut workers, 101, 5).unwrap();
        assert!(workers.missing_review(&id).contains("expired"));

        // Cancelled.
        let (mut workers, id) = held();
        workers.registry.decide_approval(&host_view(&scope), &id, ApprovalDecision::Deny).unwrap();
        again(&mut workers, 1, 5).unwrap();
        assert_eq!(workers.missing_review(&id), "stale_context");

        // OFF and ON again.
        again(&mut held().0, 1, 7).unwrap();

        // Replaced by the same window's next review, never by another's.
        let (mut workers, id) = held();
        workers.void_reviews("space", |t| t.owner == "other");
        workers.void_reviews("elsewhere", |_| true);
        assert!(workers.tickets.contains_key(&id));
        workers.void_reviews("space", |t| t.owner == "main");
        again(&mut workers, 1, 5).unwrap();

        // Never once its approval has started.
        let (mut workers, id) = held();
        workers.tickets.get_mut(&id).unwrap().begin_approval().unwrap();
        workers.void_reviews("space", |_| true);
        assert!(workers.tickets.contains_key(&id));
    }

    fn rename(model: &mut Workspace, tab: u32, title: &str) {
        model
            .apply(WorkspaceCommand::RenameTab { tab_id: tab, title: title.into() }, 2.)
            .unwrap();
    }

    fn follow(workers: &mut Workers, model: &Workspace) {
        for run in workers.live.values_mut() {
            run.follow_tab(model, 5);
        }
    }

    fn send(workers: &mut Workers, id: &str, request: &str, text: &str) {
        let run = workers.live.get_mut(id).unwrap();
        run.inbox.send("user", id, request, text, None, None).unwrap();
    }

    #[test]
    fn swap_cwd_change_and_rename_keep_messages_and_reports_on_the_original_run() {
        let (mut workers, mut model, scope, [a, b]) = two_live_workers();
        let space = scope.space_id.clone();
        let (tab_a, tab_b) = (workers.live[&a].tab, workers.live[&b].tab);
        send(&mut workers, &a, "m1", "for alpha");
        workers.live.get_mut(&a).unwrap().report = Some("alpha report".into());

        let place = WorkspaceCommand::PlaceTab {
            tab_id: tab_b,
            target_tab_id: tab_a,
            edge: TabEdge::Before,
        };
        model.apply(place, 2.).unwrap();
        let order: Vec<_> = model.spaces()[0].tabs.iter().map(|t| t.id).collect();
        let at = |tab| order.iter().position(|id| *id == tab).unwrap();
        assert!(at(tab_b) < at(tab_a), "the tabs must really swap");
        let leaf_id = workers.live[&a].pane;
        let cwd = PaneAction::SetCwd { leaf_id, cwd: "/elsewhere".into() };
        model.apply_pane(tab_a, cwd).unwrap();
        assert!(model.pane_cwd_matches(tab_a, leaf_id, "/elsewhere"));
        rename(&mut model, tab_a, "gamma");
        follow(&mut workers, &model);

        // Both sends are repeated, as a client does after a lost response.
        for _ in 0..2 {
            send(&mut workers, &a, "m2", "after rename");
            send(&mut workers, &b, "m2", "for beta");
        }
        assert_eq!(workers.run_for_pty(&space, 10), Some(a.clone()));
        assert_eq!(workers.run_for_pty(&space, 11), Some(b.clone()));
        let snapshot = workers.snapshot(&host_view(&scope));
        let runs = snapshot["runs"].as_array().unwrap();
        assert_eq!(runs.len(), 2);
        let row = |id: &str| runs.iter().find(|r| r["runId"] == id).unwrap();
        let texts = |id: &str| {
            let list = row(id)["messages"].as_array().unwrap();
            list.iter().map(|m| m["text"].as_str().unwrap()).collect::<Vec<_>>()
        };
        assert_eq!(row(&a)["tabName"], "gamma");
        assert_eq!(row(&a)["report"], "alpha report");
        assert_eq!(texts(&a), ["for alpha", "after rename"]);
        assert_eq!(row(&b)["tabName"], "beta");
        assert_eq!(row(&b)["report"], Value::Null);
        assert_eq!(texts(&b), ["for beta"]);
    }

    #[test]
    fn renamed_worker_never_receives_mail_for_a_reused_or_duplicate_name() {
        let (mut workers, mut model, scope, [a, b]) = two_live_workers();
        let (tab_a, tab_b) = (workers.live[&a].tab, workers.live[&b].tab);
        rename(&mut model, tab_a, "gamma");
        follow(&mut workers, &model);
        // The registry holds the assigned name until the worker exits.
        assert_eq!(
            reserve(&mut workers, &scope, "old", &["alpha"]),
            Err(RegistryError::AmbiguousTab)
        );
        // The new name is a separate assignment with its own run.
        let fresh = reserve(&mut workers, &scope, "new", &["gamma"]).unwrap();
        assert!(![&a, &b].contains(&&fresh.members[0].run_id));

        // The other worker now takes the freed title; the run id still decides.
        rename(&mut model, tab_b, "alpha");
        follow(&mut workers, &model);
        send(&mut workers, &b, "m1", "for run b");
        assert_eq!(workers.live[&a].name, "gamma");
        assert_eq!(workers.live[&b].name, "alpha");
        assert!(workers.live[&a].inbox.list(&a).unwrap().is_empty());
        assert_eq!(workers.live[&b].inbox.list(&b).unwrap().len(), 1);

        // Exit frees the assigned name, and reuse gets another run id.
        workers.registry.record_exit(&host_view(&scope), &a, "10").unwrap();
        let reused = reserve(&mut workers, &scope, "reuse", &["alpha"]).unwrap();
        assert!(![&a, &b, &fresh.members[0].run_id].contains(&&reused.members[0].run_id));
    }

    #[test]
    fn empty_name_is_refused_and_same_name_in_another_space_stays_separate() {
        let (mut workers, mut model, scope, [a, _]) = two_live_workers();
        for name in ["", " ", " alpha"] {
            assert_eq!(
                reserve(&mut workers, &scope, "empty", &[name]),
                Err(RegistryError::InvalidParams)
            );
        }
        assert!(super::super::worker_tabs::stage(&model, &scope.space_id, "", None).is_err());

        let root = model.spaces()[0].meta.root.clone();
        let create = WorkspaceCommand::CreateSpace {
            name: "B".into(),
            root,
            env: WorkspaceEnv::default(),
        };
        model.apply(create, 2.).unwrap();
        let other = model.active_id().unwrap().to_owned();
        assert_ne!(other, scope.space_id);
        let other_scope = SpaceScope::new("boot", &other, "sess").unwrap();
        let batch = reserve(&mut workers, &other_scope, "req", &["alpha"]).unwrap();
        let run_id = batch.members[0].run_id.clone();
        assert_ne!(run_id, a);
        let staged = super::super::worker_tabs::stage(&model, &other, "alpha", Some("codex")).unwrap();
        let run = Live { tab: staged.tab, pane: staged.leaf, pty: 12, ..live(&other) };
        workers.live.insert(run_id.clone(), run);
        follow(&mut workers, &staged.model);
        send(&mut workers, &run_id, "m1", "other space");
        assert!(workers.live[&a].inbox.list(&a).unwrap().is_empty());
        assert_eq!(workers.run_for_pty(&scope.space_id, 12), None);
        assert_eq!(workers.run_for_pty(&other, 12), Some(run_id.clone()));
        let ids = |scope| {
            let snapshot = workers.snapshot(&host_view(scope));
            let runs = snapshot["runs"].as_array().unwrap();
            runs.iter().map(|r| r["runId"].as_str().unwrap().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(ids(&other_scope), [run_id]);
        assert_eq!(ids(&scope).len(), 2);
    }

    #[test]
    fn private_or_moved_tab_hides_the_run_and_keeps_it_manual() {
        let (mut workers, mut model, scope, [a, b]) = two_live_workers();
        let (tab_a, tab_b) = (workers.live[&a].tab, workers.live[&b].tab);
        let set_private = |model: &mut Workspace, private| {
            let tabs = &mut model.spaces_mut()[0].tabs;
            let tab = tabs.iter_mut().find(|t| t.id == tab_a).unwrap();
            let TabKind::Terminal(terminal) = &mut tab.kind else {
                panic!("worker tab must be a terminal");
            };
            terminal.private = private;
        };
        let visible = |workers: &Workers| {
            workers.snapshot(&host_view(&scope))["runs"].as_array().unwrap().len()
        };
        set_private(&mut model, true);
        follow(&mut workers, &model);
        assert!(!stoppable(&workers.live[&a], &scope.space_id, 5, 4));
        assert!(stoppable(&workers.live[&b], &scope.space_id, 5, 4));
        assert_eq!(visible(&workers), 1);

        // Leaving private mode shows the run but does not restore agent control.
        set_private(&mut model, false);
        follow(&mut workers, &model);
        assert_eq!(visible(&workers), 2);
        assert!(!stoppable(&workers.live[&a], &scope.space_id, 5, 4));

        let create = WorkspaceCommand::CreateSpace {
            name: "B".into(),
            root: None,
            env: WorkspaceEnv::default(),
        };
        model.apply(create, 2.).unwrap();
        let target_space_id = model.active_id().unwrap().to_owned();
        model
            .apply(WorkspaceCommand::MoveTab { tab_id: tab_b, target_space_id }, 3.)
            .unwrap();
        follow(&mut workers, &model);
        assert!(!stoppable(&workers.live[&b], &scope.space_id, 5, 4));
        assert_eq!(visible(&workers), 1);
    }

    #[test]
    fn host_requests_cannot_complete_or_follow_up_a_run() {
        let parse = |action: Value| {
            serde_json::from_value::<Request>(json!({
                "spaceId":"s","activationEpoch":1,"bootId":"b","action":action
            }))
        };
        assert!(parse(json!({"kind":"takeover","runId":"r","revision":1})).is_ok());
        for kind in ["taskComplete", "complete", "followUp", "taskReport"] {
            assert!(
                parse(json!({"kind":kind,"runId":"r","revision":1})).is_err(),
                "{kind} must be refused"
            );
        }
    }

    #[test]
    fn stop_validation_rejects_stale_scope_epoch_revision_and_manual_or_hidden() {
        let base = live("space");
        assert!(stoppable(&base, "space", 5, 4));
        assert!(!stoppable(&base, "other", 5, 4));
        assert!(!stoppable(&base, "space", 6, 4));
        assert!(!stoppable(&base, "space", 5, 5));
        let mut manual = live("space");
        manual.manual = true;
        assert!(!stoppable(&manual, "space", 5, 4));
        let mut hidden = live("space");
        hidden.hidden = true;
        assert!(!stoppable(&hidden, "space", 5, 4));
    }

    #[test]
    fn snapshot_exposes_role_status_and_stop_capability() {
        let mut workers = Workers::default();
        let running = live("space");
        let mut reported = live("space");
        reported.report = Some("done".into());
        reported.tab = 2;
        let mut complete = live("space");
        complete.complete = true;
        complete.tab = 3;
        let mut manual = live("space");
        manual.manual = true;
        manual.tab = 4;
        for (id, run) in [
            ("running", running),
            ("reported", reported),
            ("complete", complete),
            ("manual", manual),
        ] {
            workers.live.insert(id.into(), run);
        }
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let view = |permissions| HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: 5,
            permissions,
            now_ms: 0,
        };
        let snapshot = workers.snapshot(&view(
            Permissions::none()
                .allow(Permission::Stop)
                .allow(Permission::Takeover),
        ));
        let runs = snapshot["runs"].as_array().unwrap();
        let by_id = |id: &str| runs.iter().find(|r| r["runId"] == id).unwrap().clone();
        assert_eq!(by_id("running")["status"], "running");
        assert_eq!(by_id("running")["role"], "worker");
        assert_eq!(by_id("running")["canStop"], true);
        assert_eq!(by_id("running")["canTakeover"], true);
        assert_eq!(by_id("reported")["status"], "reported");
        assert_eq!(by_id("complete")["status"], "complete");
        assert_eq!(by_id("complete")["canStop"], true);
        assert_eq!(by_id("manual")["status"], "manual");
        assert_eq!(by_id("manual")["canStop"], false);
        // Assign is absent here, so nobody can send; a completed worker is
        // refused even when the caller later gains Assign.
        assert_eq!(by_id("running")["canSend"], false);
        let sender = workers.snapshot(&view(Permissions::none().allow(Permission::Assign)));
        let sent = sender["runs"].as_array().unwrap();
        let can_send = |id: &str| {
            sent.iter().find(|r| r["runId"] == id).unwrap()["canSend"].clone()
        };
        assert_eq!(can_send("running"), true);
        assert_eq!(can_send("complete"), false);
        assert_eq!(can_send("manual"), false);
        let denied = workers.snapshot(&view(Permissions::none()));
        assert!(denied["runs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["canStop"] == false));
    }

    #[test]
    fn manual_brief_waits_for_a_person_until_a_report_or_a_dismissal() {
        let mut workers = Workers::default();
        let waiting = Live { paste: Some("do it".into()), ..live("space") };
        workers.live.insert("r".into(), waiting);
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let row = |workers: &Workers, permissions| {
            let view = HostView { permissions, ..host_view(&scope) };
            workers.snapshot(&view)["runs"][0].clone()
        };
        let assign = Permissions::none().allow(Permission::Assign);
        let shown = row(&workers, assign);
        assert_eq!((&shown["status"], &shown["brief"]), (&json!("waiting_paste"), &json!("do it")));
        let viewer = row(&workers, Permissions::none());
        assert_eq!((&viewer["status"], viewer.get("brief")), (&json!("waiting_paste"), None));

        workers.live.get_mut("r").unwrap().set_report("started", None);
        let shown = row(&workers, assign);
        assert_eq!((&shown["status"], shown.get("brief")), (&json!("reported"), None));

        let run = workers.live.get_mut("r").unwrap();
        *run = Live { paste: None, ..live("space") };
        assert_eq!(row(&workers, assign)["status"], "running");
        let dismiss = json!({"spaceId":"s","activationEpoch":1,"bootId":"b",
            "action":{"kind":"dismissBrief","runId":"r","revision":1}});
        assert!(serde_json::from_value::<Request>(dismiss).is_ok());
    }

    #[test]
    fn a_call_from_the_worker_ends_the_wait_for_its_paste_but_not_the_typing() {
        for (state, left) in [(None, false), (Some("typed"), false), (Some("typing"), true)] {
            let mut run = Live { paste: Some("do it".into()), paste_state: state, ..live("space") };
            run.called();
            assert_eq!(run_status(&run) == "waiting_paste", left, "{state:?}");
            assert_eq!(run.paste_state, state.filter(|_| left));
        }
    }

    #[test]
    fn each_typing_result_is_listed_for_a_reader_who_may_assign() {
        let mut workers = Workers::default();
        let run = Live {
            paste: Some("do it".into()),
            paste_state: Some("typing"),
            ..live("space")
        };
        workers.live.insert("r".into(), run);
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let assign = Permissions::none().allow(Permission::Assign);
        let row = |workers: &Workers, permissions| {
            let view = HostView { permissions, ..host_view(&scope) };
            workers.snapshot(&view)["runs"][0].clone()
        };
        let typing = row(&workers, assign);
        assert_eq!(
            (&typing["status"], &typing["brief"], &typing["pasteState"]),
            (&json!("waiting_paste"), &json!("do it"), &json!("typing"))
        );
        for (result, state) in [
            (TypeBrief::NotReady, "not_ready"),
            (TypeBrief::Question, "question"),
            (TypeBrief::Typed, "typed"),
            (TypeBrief::Pasted, "pasted"),
        ] {
            workers.worker_typed("space", "r", 3, result);
            let shown = row(&workers, assign);
            assert_eq!(shown["status"], "waiting_paste");
            assert_eq!(shown["brief"], "do it");
            assert_eq!(shown["pasteState"], state);
        }
        let viewer = row(&workers, Permissions::none());
        assert_eq!(viewer["status"], "waiting_paste");
        assert!(viewer.get("brief").is_none() && viewer.get("pasteState").is_none());

        // Tyller's paste only misses the Enter; the text stays there to copy again.
        let mut sent = workers.live["r"].paste.clone().map(|text| Live {
            paste: Some(text),
            paste_state: Some("pasted"),
            updated_at: 100,
            ..live("space")
        });
        sent.as_mut().unwrap().submitted((101, 0));
        assert!(sent.unwrap().paste.is_none());

        workers.worker_typed("space", "r", 3, TypeBrief::Stopped);
        let stopped = row(&workers, assign);
        assert_eq!(stopped["status"], "waiting_paste");
        assert_eq!(stopped["brief"], "do it", "the text is kept for the person");
        assert!(stopped.get("pasteState").is_none(), "typing ends on Stopped");
        workers.worker_typed("space", "r", 3, TypeBrief::Sent);
        let sent = row(&workers, assign);
        assert_eq!(sent["status"], "running");
        assert!(sent.get("brief").is_none() && sent.get("pasteState").is_none());
    }

    #[test]
    fn a_refused_typing_thread_returns_under_held_lock_and_keeps_text() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::mpsc;
        use std::time::Duration;
        use tauri::test::{mock_builder, mock_context, noop_assets};

        let mut host = Workers::default();
        let worker = Live {
            pty: 3,
            paste: Some("worker text".into()),
            paste_state: Some("typing"),
            ..live("space")
        };
        host.live.insert("r".into(), worker);
        let mut c = delegation::tests::coordinator(1, true, 2);
        c.paste = Some("coord text".into());
        c.paste_state = Some("typing");
        host.coordinators.insert("space".into(), c);

        let app = mock_builder()
            .manage(Mutex::new(host))
            .build(mock_context(noop_assets()))
            .unwrap();
        let state = app.state::<Mutex<Workers>>();
        let mut guard = state.lock().unwrap();
        let store_ran = Arc::new(AtomicBool::new(false));
        let flag = store_ran.clone();
        let sync_flag = store_ran.clone();
        let handle = app.handle().clone();
        let lock_state = |app: &tauri::AppHandle<tauri::test::MockRuntime>| {
            let state = app.state::<Mutex<Workers>>();
            let held = state.lock();
            held.is_ok()
        };
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::spawn(move || {
            let started = type_brief_with_spawn(
                &handle,
                "r",
                "space",
                3,
                "worker text".into(),
                |_| true,
                move |app, _| {
                    flag.store(true, Ordering::SeqCst);
                    lock_state(app);
                },
                |_work| Err(std::io::Error::other("refused")),
                move |app, _| {
                    sync_flag.store(true, Ordering::SeqCst);
                    lock_state(app);
                },
            );
            let _ = tx.send(started);
        });
        assert!(
            !rx.recv_timeout(Duration::from_secs(1))
                .expect("returns while the workers lock is held"),
            "the thread did not start"
        );
        spawned.join().unwrap();
        assert!(!store_ran.load(Ordering::SeqCst), "no store while the lock is held");
        guard.worker_typed("space", "r", 3, TypeBrief::Stopped);
        guard.coordinator_typed("space", 2, TypeBrief::Stopped);
        assert_eq!(guard.live["r"].paste.as_deref(), Some("worker text"));
        assert!(guard.live["r"].paste_state.is_none());
        assert_eq!(guard.coordinators["space"].paste.as_deref(), Some("coord text"));
        assert!(guard.coordinators["space"].paste_state.is_none());
    }

    #[test]
    fn a_coordinator_that_still_waits_keeps_its_text_without_a_paste_state_on_stopped() {
        let mut workers = Workers::default();
        let mut c = delegation::tests::coordinator(1, true, 2);
        c.paste = Some("start text".into());
        c.paste_state = Some("typing");
        workers.coordinators.insert("space".into(), c);
        workers.coordinator_typed("space", 2, TypeBrief::Stopped);
        let c = &workers.coordinators["space"];
        assert_eq!(c.paste.as_deref(), Some("start text"));
        assert!(c.paste_state.is_none());

        let mut by_hand = delegation::tests::coordinator(1, true, 2);
        by_hand.by_hand = true;
        by_hand.paste = Some("start text".into());
        by_hand.paste_state = Some("typing");
        workers.coordinators.insert("space".into(), by_hand);
        workers.coordinator_typed("space", 2, TypeBrief::Stopped);
        let c = &workers.coordinators["space"];
        assert_eq!(c.paste.as_deref(), Some("start text"));
        assert_eq!(c.paste_state, Some("typing"), "a hand-bound one is untouched");
    }

    #[test]
    fn typing_stops_on_a_private_tab_takeover_dismiss_or_report() {
        let (mut workers, mut model, scope, [a, b]) = two_live_workers();
        let space = scope.space_id.clone();
        for run in workers.live.values_mut() {
            run.coordinator = Some(2);
            run.revision = 1;
            run.paste = Some("task".into());
            run.paste_state = Some("typing");
        }
        assert!(workers.still_typing(&a, &space, 10, true));
        assert!(!workers.still_typing(&a, &space, 10, false), "hidden tab or moved leaf");
        assert!(!workers.still_typing(&a, &space, 9, true), "another process");

        // A private tab stops it.
        let tab_a = workers.live[&a].tab;
        let tabs = &mut model.spaces_mut()[0].tabs;
        let tab = tabs.iter_mut().find(|t| t.id == tab_a).unwrap();
        let TabKind::Terminal(terminal) = &mut tab.kind else {
            panic!("worker tab must be a terminal");
        };
        terminal.private = true;
        follow(&mut workers, &model);
        assert!(!workers.still_typing(&a, &space, 10, true));
        workers.worker_typed(&space, &a, 10, TypeBrief::Stopped);
        assert_eq!(workers.live[&a].paste_state, Some("typing"), "a private tab is untouched");

        // A takeover stops it.
        workers.coordinators.insert(space.clone(), delegation::tests::coordinator(5, true, 2));
        let all = view_with(&scope, Permissions::none().allow(Permission::Takeover));
        workers.take_over(&all, &b, 1).unwrap();
        assert!(workers.live[&b].paste_state.is_none());
        assert_eq!(workers.live[&b].paste.as_deref(), Some("task"));
        workers.worker_typed(&space, &b, 11, TypeBrief::Stopped);
        assert!(workers.live[&b].paste_state.is_none(), "a taken-over run is untouched");
        assert_eq!(workers.live[&b].paste.as_deref(), Some("task"));
        assert!(!workers.still_typing(&b, &space, 11, true));

        // A report stops it.
        {
            let run = workers.live.get_mut(&b).unwrap();
            run.paste = Some("task".into());
            run.paste_state = Some("typing");
            run.manual = false;
        }
        assert!(workers.still_typing(&b, &space, 11, true));
        let run = workers.live.get_mut(&b).unwrap();
        run.set_report("started", None);
        assert!(run.paste_state.is_none());
        assert!(!workers.still_typing(&b, &space, 11, true));

        // A dismissal stops it.
        let run = workers.live.get_mut(&b).unwrap();
        run.manual = false;
        run.revision = 1;
        run.paste = Some("task".into());
        run.paste_state = Some("typing");
        assert!(workers.still_typing(&b, &space, 11, true));
        let assign = view_with(&scope, Permissions::none().allow(Permission::Assign));
        workers.dismiss_brief(&assign, &b, 1).unwrap();
        assert!(workers.live[&b].paste.is_none() && workers.live[&b].paste_state.is_none());
        assert!(!workers.still_typing(&b, &space, 11, true));
    }

    #[test]
    fn stopped_run_is_removed_so_a_duplicate_call_is_stale() {
        let mut workers = Workers::default();
        workers.live.insert("r".into(), live("space"));
        assert!(workers.live.remove("r").is_some());
        assert!(!workers.live.contains_key("r"));
    }

    fn view_with(scope: &SpaceScope, permissions: Permissions) -> HostView<'_> {
        HostView { permissions, ..host_view(scope) }
    }

    #[test]
    fn returning_a_taken_over_run_revives_nothing_older() {
        let (mut workers, model, scope, [a, b]) = two_live_workers();
        let space = scope.space_id.clone();
        for run in workers.live.values_mut() {
            run.coordinator = Some(2);
            run.revision = 1;
        }
        let bind = |live, pty| delegation::tests::coordinator(5, live, pty);
        workers.coordinators.insert(space.clone(), bind(true, 2));
        let all = view_with(&scope, Permissions::none().allow(Permission::Takeover));
        let offered = |w: &Workers, id: &str| {
            let runs = w.snapshot(&all)["runs"].clone();
            let row = runs.as_array().unwrap().iter().find(|r| r["runId"] == id).unwrap().clone();
            row["canReturn"].as_bool().unwrap()
        };
        assert!(!offered(&workers, &a), "nothing to return before a takeover");
        send(&mut workers, &a, "early", "sent before the takeover");
        workers.live.get_mut(&a).unwrap().task_revision = 7;
        workers.report_seq = 7;
        workers.take_over(&all, &a, 1).unwrap();
        assert!(offered(&workers, &a) && !offered(&workers, &b));
        let viewer = workers.snapshot(&view_with(&scope, Permissions::none()));
        assert!(viewer["runs"].as_array().unwrap().iter().all(|r| r["canReturn"] == false));

        // Wrong revision, missing permission, other activation, other coordinator.
        assert!(workers.return_run(&all, &a, 1).is_err());
        assert!(workers.return_run(&host_view(&scope), &a, 2).is_err());
        assert!(workers.return_run(&HostView { activation_epoch: 7, ..all }, &a, 2).is_err());
        for gone in [None, Some(bind(false, 2)), Some(bind(true, 9))] {
            workers.coordinators.remove(&space);
            workers.coordinators.extend(gone.map(|c| (space.clone(), c)));
            assert!(!offered(&workers, &a));
            assert!(workers.return_run(&all, &a, 2).is_err());
        }

        workers.coordinators.insert(space.clone(), bind(true, 2));
        workers.return_run(&all, &a, 2).unwrap();
        assert!(!offered(&workers, &a));
        let run = &workers.live[&a];
        assert_eq!((run.revision, run.manual, run.task_revision), (3, false, 8));
        assert!(run.taken_over, "a taken-over worker never counts as own again");
        assert!(!allow::own_worker(run, 2, &space, 5, "sess"));
        assert!(!allow::auto_stop(Approval::Always, run, 2, &space, 5, "sess"));
        assert!(!continuation::Past::of(&a, run).unwrap().own_for("sess"));
        assert!(stoppable(run, &space, 5, 3));
        assert!(!stoppable(run, &space, 5, 1) && !stoppable(run, &space, 5, 2));
        assert!(run.inbox.list(&a).unwrap().iter().all(|m| m.withdrawn));
        send(&mut workers, &a, "new", "sent after the return");
        assert!(!workers.live[&a].inbox.list(&a).unwrap()[1].withdrawn);
        assert!(workers.return_run(&all, &a, 3).is_err());

        // A run that became manual on its own was never taken over.
        workers.live.get_mut(&b).unwrap().follow_tab(&model, 6);
        assert!(workers.live[&b].manual && !offered(&workers, &b));
    }

    #[test]
    fn waiting_counts_only_what_the_caller_may_decide() {
        use super::super::task_list::{Change, Status};
        use delegation::tests::{coordinator, stop_for};
        let mut tasklists = tasks::TaskLists::default();
        let now = clock();
        let run = Live { coordinator: Some(2), ..live("space") };
        let with_task = tasklists.create("space", "Stop me", "", now).unwrap();
        tasklists
            .start_run("space", Some(with_task.id), "run", "Stop me", false, now)
            .unwrap();
        let mut c = coordinator(5, true, 2);
        c.stops.insert("s".into(), stop_for("run", &run, now + 60_000));
        let stored = tasklists.create("space", "Stored", "", now).unwrap();
        tasklists
            .update_person(
                "space",
                stored.id,
                1,
                Change { status: Some(Status::NeedsYou), ..Default::default() },
                now,
            )
            .unwrap();
        let mut workers = Workers { tasklists, ..Workers::default() };
        workers.live.insert("run".into(), run);
        workers.coordinators.insert("space".into(), c);
        let none = Permissions::none();
        let decide = none.allow(Permission::Assign).allow(Permission::Approve);
        let count = |w: &Workers, session, p| w.waiting("space", Some((session, p)));
        assert_eq!(workers.waiting("space", None), 2);
        assert_eq!(workers.waiting("other", None), 0);
        assert_eq!(count(&workers, "sess", decide.allow(Permission::Stop)), 2);
        assert_eq!(count(&workers, "sess", decide), 1, "the stop needs Stop");
        assert_eq!(count(&workers, "sess", none.allow(Permission::Stop)), 1);
        assert_eq!(count(&workers, "elsewhere", none.allow(Permission::Stop)), 0);
        assert_eq!(count(&workers, "sess", none), 0);
        // The task is done, its worker still open: the bar must ask all the same.
        let task = workers.tasklists.tasks("space").iter().find(|t| t.id == with_task.id).unwrap();
        let (id, revision) = (task.id, task.revision);
        let done = Change { status: Some(Status::Done), ..Default::default() };
        workers.tasklists.update_person("space", id, revision, done, now).unwrap();
        assert_eq!(workers.waiting("space", None), 2);
        assert_eq!(count(&workers, "sess", none.allow(Permission::Stop)), 1);
        assert_eq!(count(&workers, "elsewhere", none.allow(Permission::Stop)), 0);
        assert_eq!(count(&workers, "sess", decide), 1, "the stop needs Stop");
        workers.coordinators.get_mut("space").unwrap().live = false;
        assert_eq!(workers.waiting("space", None), 1, "a stored Needs you still counts");
    }

    #[test]
    fn artifact_confined_to_trusted_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("report.md"), "ok").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/nested.txt"), "ok").unwrap();
        std::fs::write(dir.path().join("outside.md"), "no").unwrap();
        let root = root.to_str().unwrap();

        let resolved = resolve_in_root(root, "report.md").unwrap();
        assert!(resolved.ends_with("report.md"));
        assert!(resolved.starts_with(dunce::canonicalize(root).unwrap().to_str().unwrap()));
        assert!(resolve_in_root(root, "sub/nested.txt").is_ok());

        for escape in ["../outside.md", "/etc/passwd", "sub/../../outside.md", "missing.md"] {
            assert!(resolve_in_root(root, escape).is_err(), "{escape} must fail");
        }
        // A directory is not an artifact attachment.
        assert_eq!(resolve_in_root(root, "sub"), Err("permission_denied".into()));
    }

    fn message(root: &str, path: Option<&str>) -> mailbox::Message {
        mailbox::Message {
            sender: "user".into(),
            recipient: "run".into(),
            request_id: "req".into(),
            text: "t".into(),
            result: Some(mailbox::ResultRef {
                root: root.into(),
                path: path.map(str::to_owned),
            }),
            withdrawn: false,
        }
    }

    #[test]
    fn a_reported_file_is_checked_and_shown_only_as_a_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("report.md"), "SECRET CONTENT").unwrap();
        std::fs::write(dir.path().join("outside.md"), "no").unwrap();
        let sized = |name: &str, len| {
            std::fs::File::create(root.join(name)).unwrap().set_len(len).unwrap();
        };
        sized("max.bin", MAX_RESULT_BYTES);
        sized("big.bin", MAX_RESULT_BYTES + 1);
        let path = root.to_str().unwrap();
        assert!(result_file(path, "max.bin").is_ok());
        assert_eq!(result_file(path, "big.bin").unwrap_err(), "too_large");
        for bad in ["../outside.md", "/etc/passwd", "sub", "missing.md"] {
            assert!(result_file(path, bad).is_err(), "{bad} must fail");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../outside.md", root.join("link.md")).unwrap();
            assert_eq!(result_file(path, "link.md").unwrap_err(), "permission_denied");
        }

        let mut workers = Workers::default();
        let mut run = live("space");
        run.set_report("done", Some(result_file(path, "report.md").unwrap()));
        workers.live.insert("r".into(), run);
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let shown = workers.snapshot(&host_view(&scope))["runs"][0].clone();
        assert_eq!(shown["artifact"], "report.md");
        assert!(!shown.to_string().contains("SECRET") && !shown.to_string().contains(path));
        // The file belongs to its report: the next report replaces both.
        workers.live.get_mut("r").unwrap().set_report("more", None);
        assert!(workers.snapshot(&host_view(&scope))["runs"][0].get("artifact").is_none());
    }

    #[test]
    fn the_login_path_is_captured_before_the_lock_for_coordinator_starts() {
        let parse = |action: Value| {
            serde_json::from_value::<Request>(json!({
                "spaceId":"s","activationEpoch":1,"bootId":"b","action":action
            }))
            .unwrap()
            .action
        };
        for action in [
            json!({"kind":"reserve","requestId":"r","members":[]}),
            json!({"kind":"approve","requestId":"r","approvalId":"a","members":[]}),
            json!({"kind":"startCoordinator","requestId":"r","provider":"claude","command":"claude","resume":false}),
        ] {
            assert!(captures_login_path(&parse(action.clone())), "{action}");
        }
        assert!(!captures_login_path(&parse(json!({"kind":"list"}))));
    }

    #[test]
    fn an_auto_start_owner_key_never_replaces_a_persons_open_review() {
        let person = Caller::Desktop("main".into());
        let auto = ticket_owner(&person, Some("auto-session-1"));
        assert_ne!(auto, ticket_owner(&person, None));
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let mut workers = Workers::default();
        let batch = reserve(&mut workers, &scope, "person", &["a"]).unwrap();
        let id = batch.approval_id.clone();
        workers.tickets.insert(
            id.clone(),
            Ticket { space: "space".into(), owner: "main".into(), batch, ..ticket() },
        );
        workers.void_reviews("space", |t| t.owner == auto && t.key != "auto");
        assert!(workers.tickets.contains_key(&id));
        workers.void_reviews("space", |t| t.owner == "main" && t.key != "next");
        assert!(!workers.tickets.contains_key(&id));
    }

    #[test]
    fn browser_rights_refuse_missing_rights_and_a_revocation_ends_the_allowance() {
        use crate::modules::web_remote::devices::{Grant, OrchestrationGrant};
        use crate::modules::web_remote::WebRemoteState;
        let mut model = Workspace::new();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "A".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                1.,
            )
            .unwrap();
        let meta = model.spaces()[0].meta.clone();
        let web = WebRemoteState::default();
        let devices = web.devices();
        let (device, _) = devices.add_with_grant_and_spaces(
            "browser",
            Grant::ALL,
            [meta.id.clone()].into(),
        );
        let epoch = devices.inventory()[0].grant_epoch;
        devices
            .set_orchestration_grant(
                &device.id,
                epoch,
                &meta.id,
                OrchestrationGrant {
                    view: true,
                    approve: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let scope = AccessScope {
            device_id: device.id.clone(),
            tab: String::new(),
            session_id: "session".into(),
            document_id: "document".into(),
            grant_epoch: devices.inventory()[0].grant_epoch,
            space_ids: [meta.id.clone()].into(),
        };
        let approve_only = browser_rights(&devices, &scope, &meta).unwrap();
        assert!(approve_only.allows(Permission::Approve));
        assert!(!approve_only.allows(Permission::Assign));
        assert!(!allow::may_allow(approve_only), "approve without assign cannot allow");
        let manage_assign = Permissions::none()
            .allow(Permission::Assign)
            .allow(Permission::Approve);
        assert!(!allow::may_set_approval(false, manage_assign));
        assert!(!allow::may_set_approval(true, Permissions::none().allow(Permission::Assign)));
        assert!(!allow::may_set_approval(true, Permissions::none().allow(Permission::Approve)));
        assert!(allow::may_set_approval(true, manage_assign));

        let epoch = devices.inventory()[0].grant_epoch;
        devices
            .set_orchestration_grant(
                &device.id,
                epoch,
                &meta.id,
                OrchestrationGrant {
                    view: true,
                    approve: true,
                    assign: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let scope = AccessScope {
            grant_epoch: devices.inventory()[0].grant_epoch,
            ..scope
        };
        let rights = browser_rights(&devices, &scope, &meta).unwrap();
        assert!(allow::may_allow(rights));
        let settings = tyller_state::settings::Settings::default();
        let provider = "claude";
        let allowance = allow::Allowance {
            id: 7,
            providers: vec![(
                provider.to_owned(),
                allow::provider_key(&settings, provider).unwrap(),
            )],
            team_revision: 0,
            root: String::new(),
            at_once: 3,
            total: 10,
            used: 0,
            active: 0,
            caller: allow::CallerProof::Browser(scope.clone()),
            session: fingerprint((
                "browser",
                &scope.device_id,
                &scope.session_id,
                &scope.document_id,
                scope.grant_epoch,
            ))
            .unwrap(),
            rights,
        };
        let team = Team::default();
        let verify = |proof: &allow::CallerProof, meta: &SpaceMeta| match proof {
            allow::CallerProof::Browser(scope) => {
                let rights = browser_rights(&devices, scope, meta)?;
                let session = fingerprint((
                    "browser",
                    &scope.device_id,
                    &scope.session_id,
                    &scope.document_id,
                    scope.grant_epoch,
                ))?;
                Ok((session, rights))
            }
            _ => Err("not a browser".to_owned()),
        };
        assert!(allowance
            .check(&meta, &team, &settings, "", &verify)
            .is_ok());
        assert!(devices.revoke(&device.id));
        assert_eq!(
            allowance
                .check(&meta, &team, &settings, "", &verify)
                .err()
                .as_deref(),
            Some("caller")
        );
    }

    #[test]
    fn set_approval_refuses_a_device_missing_each_of_its_three_rights() {
        use crate::modules::web_remote::devices::{Grant, OrchestrationGrant};
        use crate::modules::web_remote::WebRemoteState;
        let mut model = Workspace::new();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "A".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                1.,
            )
            .unwrap();
        let meta = model.spaces()[0].meta.clone();
        let web = WebRemoteState::default();
        let devices = web.devices();
        let (device, _) = devices.add_with_grant_and_spaces(
            "browser",
            Grant::ALL,
            [meta.id.clone()].into(),
        );
        for (grant, expected) in [
            (
                OrchestrationGrant {
                    view: true,
                    assign: true,
                    approve: true,
                    ..Default::default()
                },
                false,
            ),
            (
                OrchestrationGrant {
                    view: true,
                    manage: true,
                    approve: true,
                    ..Default::default()
                },
                true,
            ),
            (
                OrchestrationGrant {
                    view: true,
                    manage: true,
                    assign: true,
                    ..Default::default()
                },
                true,
            ),
        ] {
            let epoch = devices.inventory()[0].grant_epoch;
            devices
                .set_orchestration_grant(&device.id, epoch, &meta.id, grant)
                .unwrap();
            let scope = AccessScope {
                device_id: device.id.clone(),
                tab: String::new(),
                session_id: "session".into(),
                document_id: "document".into(),
                grant_epoch: devices.inventory()[0].grant_epoch,
                space_ids: [meta.id.clone()].into(),
            };
            let rights = browser_rights(&devices, &scope, &meta).unwrap();
            let manage = browser_manage(&devices, &scope, &meta.id);
            assert_eq!(manage, expected, "manage comes from the grant");
            assert!(
                !allow::may_set_approval(manage, rights),
                "setApproval needs manage, assign and approve"
            );
        }
        let epoch = devices.inventory()[0].grant_epoch;
        devices
            .set_orchestration_grant(
                &device.id,
                epoch,
                &meta.id,
                OrchestrationGrant {
                    view: true,
                    manage: true,
                    assign: true,
                    approve: true,
                    ..Default::default()
                },
            )
            .unwrap();
        let scope = AccessScope {
            device_id: device.id.clone(),
            tab: String::new(),
            session_id: "session".into(),
            document_id: "document".into(),
            grant_epoch: devices.inventory()[0].grant_epoch,
            space_ids: [meta.id.clone()].into(),
        };
        let rights = browser_rights(&devices, &scope, &meta).unwrap();
        assert!(allow::may_set_approval(browser_manage(&devices, &scope, &meta.id), rights));
    }

    #[test]
    fn an_absolute_path_inside_the_root_is_kept_as_the_relative_one() {
        let dir = tempfile::tempdir().unwrap();
        let (root, outside) = (dir.path().join("root"), dir.path().join("root-2"));
        for folder in [&root, &outside] {
            std::fs::create_dir_all(folder.join("out")).unwrap();
            std::fs::write(folder.join("out/a.md"), "x").unwrap();
        }
        let at = root.to_str().unwrap();
        let text = |path: std::path::PathBuf| path.to_str().unwrap().to_owned();
        let stored = |path: &str| result_file(at, path).map(|file| file.path.unwrap());
        assert_eq!(stored(&text(root.join("out").join("a.md"))), Ok("out/a.md".into()));
        assert_eq!(stored("out/a.md"), Ok("out/a.md".into()));
        let refused = |path: &str| file_refused(stored(path).unwrap_err());
        let one = refused(&text(outside.join("out/a.md")));
        assert!(one.contains("workspace folder") && one.contains("in the message"), "{one}");
        // Missing and existing files outside get the same answer.
        for path in [
            text(outside.join("out/none.md")),
            text(root.join("out/../../root-2/out/a.md")),
            "../root-2/out/a.md".into(),
            text(root.clone()),
            "out/none.md".into(),
            r"C:\Users\x\a.md".into(),
            r"\\?\C:\x".into(),
            "C:a.md".into(),
        ] {
            assert_eq!(refused(&path), one, "{path}");
        }
        assert_eq!(file_refused("too_large".into()), "too_large");
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink(&outside, root.join("away")).unwrap();
            symlink(&root, dir.path().join("alias")).unwrap();
            for path in ["away/out/a.md", "away/out/none.md"] {
                assert_eq!(refused(path), one);
                assert_eq!(refused(&text(root.join(path))), one);
            }
            let alias = text(dir.path().join("alias/out/a.md"));
            assert_eq!(stored(&alias), Ok("out/a.md".into()), "resolved before it is compared");
        }
        #[cfg(windows)]
        {
            let real = std::fs::canonicalize(root.join("out/a.md")).unwrap();
            assert!(real.to_str().unwrap().starts_with(r"\\?\"));
            assert_eq!(stored(&text(real)), Ok("out/a.md".into()));
            assert_eq!(stored(&text(root.join("out/a.md")).to_uppercase()), Ok("out/a.md".into()));
        }
    }

    #[test]
    fn artifact_authorized_only_for_current_root_and_exact_path() {
        let artifact_authorized = |messages: &[mailbox::Message], base: &str, path: &str| {
            super::artifact_authorized(messages.iter().filter_map(|m| m.result.as_ref()), base, path)
        };
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        let other = dir.path().join("other");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        // A worker's current root is canonical.
        let [root, other] = [root, other].map(|dir| dunce::canonicalize(dir).unwrap());
        let root = root.to_str().unwrap();
        let other = other.to_str().unwrap();

        assert!(artifact_authorized(&[message(root, Some("report.md"))], root, "report.md"));
        // Root must resolve to the same directory as the worker's current root.
        assert!(!artifact_authorized(&[message(other, Some("report.md"))], root, "report.md"));
        // Path must match exactly, not by traversal.
        assert!(!artifact_authorized(&[message(root, Some("report.md"))], root, "../report.md"));
        assert!(!artifact_authorized(&[message(root, None)], root, "report.md"));
        assert!(!artifact_authorized(&[], root, "report.md"));
    }

    fn auto_perms() -> Permissions {
        Permissions::none()
            .allow(Permission::Assign)
            .allow(Permission::Approve)
            .allow(Permission::Takeover)
            .allow(Permission::Stop)
    }

    fn desktop_label_session(label: &str) -> String {
        match label.strip_prefix("host:") {
            Some(window) => fingerprint(("host", window)).unwrap(),
            None => fingerprint(("desktop", label)).unwrap(),
        }
    }

    fn desktop_session(caller: &Caller) -> String {
        match caller {
            Caller::Desktop(label) => desktop_label_session(label),
            Caller::Browser(_) => panic!("test caller is the desktop"),
        }
    }

    struct AutoRig {
        _dir: tempfile::TempDir,
        space: String,
        team_path: PathBuf,
        meta: SpaceMeta,
        epoch: u64,
        settings: tyller_state::settings::Settings,
        workers: Mutex<Workers>,
        model: Workspace,
    }

    impl AutoRig {
        fn new(approval: Approval) -> Self {
            use tyller_state::workspace::WorkspaceCommand;
            let dir = tempfile::tempdir().unwrap();
            let root = dir.path().join("root");
            std::fs::create_dir_all(&root).unwrap();
            let root = std::fs::canonicalize(&root).unwrap();
            let root_s = root.to_string_lossy().into_owned();
            let workspace_path = dir.path().join("workspace.json");
            let mut model = Workspace::new();
            model
                .apply(
                    WorkspaceCommand::CreateSpace {
                        name: "A".into(),
                        root: Some(root_s.clone()),
                        env: WorkspaceEnv::Local,
                    },
                    1.0,
                )
                .unwrap();
            let space = model.active_id().unwrap().to_owned();
            let now = model.spaces()[0].meta.orchestration.unwrap_or_default();
            model
                .apply(
                    WorkspaceCommand::SetOrchestration {
                        space_id: space.clone(),
                        enabled: true,
                        expected_revision: now.revision,
                        activation_epoch: now.activation_epoch,
                    },
                    2.0,
                )
                .unwrap();
            let meta = model.spaces()[0].meta.clone();
            let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
            let coord_epoch = meta.orchestration.unwrap().activation_epoch;
            let team_path = team_store::path(&workspace_path, &space, &root_s).unwrap();
            team_store::save(
                &team_path,
                Team { mcp: true, approval: Some(approval), ..Default::default() },
            )
            .unwrap();
            let exe = std::env::current_exe().unwrap();
            let command = format!("'{}'", exe.display());
            let mut settings = tyller_state::settings::Settings::default();
            let patch = json!({"cliAgents":{"stored":{"overrides":{
                "claude":{"command":command},
                "codex":{"command":command},
                "pi":{"command":command}
            }}}});
            settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
            let mut host = Workers::default();
            let tasks_path = team_store::tasks_path(&workspace_path, &space, &root_s).unwrap();
            host.tasks.ensure(&space, tasks_path);
            host.coordinators
                .insert(space.clone(), delegation::tests::coordinator(coord_epoch, true, 2));
            Self {
                _dir: dir,
                space,
                team_path,
                meta,
                epoch,
                settings,
                workers: Mutex::new(host),
                model,
            }
        }

        fn team(&self) -> Team {
            team_store::load(&self.team_path).unwrap()
        }

        fn host_session(&self) -> String {
            Caller::host_session(&self.meta).unwrap()
        }

        fn write_team(&self, change: impl FnOnce(&mut Team)) -> Team {
            let mut team = self.team();
            change(&mut team);
            team_store::save(&self.team_path, team).unwrap()
        }

        fn install_allowance(&self, provider: &str, model: Option<&str>) {
            let team = self.team();
            let allowance = allow::Allowance {
                id: 1,
                providers: vec![allow::allows_model_entry(&self.settings, provider, model).unwrap()],
                team_revision: team.revision,
                root: self.meta.root.clone().unwrap_or_default(),
                at_once: 3,
                total: 10,
                used: 0,
                active: 0,
                caller: allow::CallerProof::Desktop("main".into()),
                session: desktop_label_session("main"),
                rights: auto_perms(),
            };
            self.workers
                .lock()
                .unwrap()
                .coordinators
                .get_mut(&self.space)
                .unwrap()
                .allow = Some(allowance);
        }


        fn admit(
            &self,
            args: &Value,
            followup_ends_live: bool,
            followup_own: bool,
        ) -> Option<delegation::PendingStart> {
            let team = self.team();
            let meta = &self.meta;
            let root = meta.root.as_deref().unwrap_or_default();
            let mut host = self.workers.lock().unwrap();
            let Workers { coordinators, auto_seq, .. } = &mut *host;
            let c = coordinators.get_mut(&self.space).unwrap();
            let result = c.propose(args, &team, &self.settings).unwrap();
            assert_eq!(result["status"], "pending_review", "{result}");
            let id = result["proposalId"].as_str().unwrap().to_owned();
            let verify = |proof: &allow::CallerProof, _: &SpaceMeta| match proof {
                allow::CallerProof::Desktop(label) => {
                    Ok((desktop_label_session(label), auto_perms()))
                }
                allow::CallerProof::Browser(_) => Err("desktop".to_owned()),
            };
            delegation::admit_auto(
                c,
                &id,
                delegation::AdmitCtx {
                    meta,
                    team: &team,
                    settings: &self.settings,
                    root,
                    space_id: &self.space,
                    boot_id: "boot",
                    epoch: self.epoch,
                    followup_ends_live,
                    followup_own,
                    verify: &verify,
                    seq: auto_seq,
                },
                clock(),
            )
        }

        fn reserve_real(&self, start: &delegation::PendingStart) -> Result<Value, String> {
            let meta = &self.meta;
            let root = meta.root.as_deref().unwrap_or_default();
            let session = desktop_session(&start.caller);
            let scope = SpaceScope::new(&start.boot_id, &start.space_id, &session)
                .map_err(failure)?;
            let view = HostView {
                scope: &scope,
                enabled: true,
                activation_epoch: start.activation_epoch,
                permissions: auto_perms(),
                now_ms: clock(),
            };
            let members = vec![start.member.clone()];
            let mut host = self.workers.lock().unwrap();
            let reply = reserve_action(ReserveCall {
                host: &mut host,
                view: &view,
                space_id: &meta.id,
                activation_epoch: start.activation_epoch,
                request_id: &start.request_id,
                members: &members,
                caller: &start.caller,
                session: &session,
                root,
                team_path: &self.team_path,
                settings: &self.settings,
                model: &self.model,
                valid_coordinator: &|c, team| c.eligible(meta, team, true),
                live_process: &|_| true,
                auto_start: Some(start),
                cli: None,
            })?;
            Ok(json!({
                "members": reply.members,
                "approvalId": reply.approval_id,
                "briefs": reply.briefs,
            }))
        }

        fn hold_slot(&self, tab: &str, n: u32) {
            let now = clock();
            let scope = SpaceScope::new("boot", &self.space, "hold").unwrap();
            let view = HostView {
                scope: &scope,
                enabled: true,
                activation_epoch: self.epoch,
                permissions: auto_perms(),
                now_ms: now,
            };
            let mut host = self.workers.lock().unwrap();
            let batch = host
                .registry
                .reserve_batch(
                    &view,
                    ReserveRequest {
                        idempotency_key: format!("hold-{tab}-{n}"),
                        fingerprint: "hold-f".into(),
                        deadline_ms: now + delegation::REVIEW_TTL_MS,
                        members: vec![MemberSpec {
                            tab_name: tab.into(),
                            provider: "claude".into(),
                            fingerprint: "hold-m".into(),
                            replaces: None,
                        }],
                    },
                )
                .unwrap();
            host.registry
                .decide_approval(&view, &batch.approval_id, ApprovalDecision::Allow)
                .unwrap();
            host.registry
                .begin_member(&view, &batch.batch_id, &batch.members[0].member_id, |_| true)
                .unwrap();
            host.registry
                .finish_spawn(
                    &view,
                    &batch.batch_id,
                    &batch.members[0].member_id,
                    SpawnOutcome::Started(SpawnBinding {
                        pane_id: format!("p{n}"),
                        pty_instance_id: format!("h{n}"),
                        pty_generation: u64::from(n),
                        boot_id: Some("boot".into()),
                        provider_session_id: None,
                    }),
                )
                .unwrap();
        }

        fn can_reserve_four(&self) -> bool {
            let now = clock();
            let scope = SpaceScope::new("boot", &self.space, "check").unwrap();
            let view = HostView {
                scope: &scope,
                enabled: true,
                activation_epoch: self.epoch,
                permissions: auto_perms(),
                now_ms: now,
            };
            let mut host = self.workers.lock().unwrap();
            host.registry
                .reserve_batch(
                    &view,
                    ReserveRequest {
                        idempotency_key: "check".into(),
                        fingerprint: "check-f".into(),
                        deadline_ms: now + delegation::REVIEW_TTL_MS,
                        members: (1..=4)
                            .map(|i| MemberSpec {
                                tab_name: format!("check-{i}"),
                                provider: "claude".into(),
                                fingerprint: format!("check-m{i}"),
                                replaces: None,
                            })
                            .collect(),
                    },
                )
                .is_ok()
        }
    }

    fn spawn_args(name: &str, request_id: &str) -> Value {
        json!({"name":name,"provider":"claude","brief":"Fix the import","requestId":request_id})
    }

    #[test]
    fn four_completed_open_workers_give_limit_reached_and_no_proposal() {
        let rig = AutoRig::new(Approval::Always);
        for (i, tab) in ["a", "b", "c", "d"].iter().enumerate() {
            rig.hold_slot(tab, i as u32 + 1);
        }
        let host_session = rig.host_session();
        {
            let mut host = rig.workers.lock().unwrap();
            for (i, tab) in ["a", "b", "c", "d"].iter().enumerate() {
                let mut run = live(&rig.space);
                run.name = (*tab).into();
                run.coordinator = Some(2);
                run.epoch = rig.epoch;
                run.pty = 0;
                run.owner_session = host_session.clone();
                run.complete = true;
                host.live.insert(format!("done-{i}"), run);
            }
        }
        let args = spawn_args("fifth", "fifth");
        let start = rig.admit(&args, false, false).expect("decides before Reserve");
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| panic!("Reserve must refuse a full Space"),
        );
        match result {
            AutoResult::LimitReached(value) => {
                assert_eq!(value["status"], "limit_reached");
                let advice = value["advice"].as_str().unwrap();
                assert!(advice.contains("same program with `agent stop --tab"), "{advice}");
            }
            _ => panic!("expected limit_reached"),
        }
        let host = rig.workers.lock().unwrap();
        assert!(!host.coordinators[&rig.space].proposals.contains_key(&start.proposal_id));
        assert!(host.tasks.finished(&rig.space).is_empty(), "no failed task");
    }

    #[test]
    fn a_used_tab_name_gives_failed_one_failed_task_and_no_proposal() {
        use super::super::worker_roles::Role;
        let rig = AutoRig::new(Approval::Always);
        rig.write_team(|team| {
            team.roles.push(Role {
                id: "review".into(),
                provider: "claude".into(),
                instructions: "review code".into(),
                skills: vec![],
            });
        });
        rig.hold_slot("taken", 1);
        let args = json!({
            "name":"taken","provider":"claude","role":"review","brief":"Fix the import",
            "requestId":"used-tab"
        });
        let start = rig.admit(&args, false, false).expect("decides before Reserve");
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| panic!("Reserve must refuse a used tab name"),
        );
        match result {
            AutoResult::Failed(reason) => {
                assert_eq!(reason, START_FAILED);
                let reply = AutoResult::failed_reply(&reason);
                assert_eq!(reply["status"], "failed");
                assert_eq!(reply["reason"], START_FAILED, "never the raw error");
            }
            _ => panic!("expected failed"),
        }
        let team = rig.team();
        let mut host = rig.workers.lock().unwrap();
        assert!(!host.coordinators[&rig.space].proposals.contains_key(&start.proposal_id));
        let finished = host.tasks.finished(&rig.space);
        assert_eq!(finished.len(), 1);
        let task = &finished[0];
        assert_eq!(task.state, "failed");
        assert_eq!(task.title, "Fix the import");
        assert_eq!(task.tab_name, "taken");
        assert_eq!(task.provider, "claude");
        assert_eq!(task.role.as_deref(), Some("review"));
        assert_eq!(task.model, None);
        assert_eq!(task.report, None);
        // A failed start is not remembered: the same request may be proposed again.
        let again = host.coordinators.get_mut(&rig.space).unwrap()
            .propose(&args, &team, &rig.settings)
            .unwrap();
        assert_eq!(again["status"], "pending_review");
    }

    #[test]
    fn a_failed_automatic_start_moves_the_topic_revision() {
        let rig = AutoRig::new(Approval::Always);
        let pty = PtyState::default();
        let revision = || {
            let mut host = rig.workers.lock().unwrap();
            panel_topic::sync_host(
                &mut host,
                &rig.model,
                "boot",
                Some(&rig.space),
                None,
                |host, view| host.refresh_runs(&pty, view, &rig.model),
            )
            .updates
            .into_iter()
            .find(|(topic, _)| topic == &format!("workers:{}", rig.space))
            .and_then(|(_, value)| value)
            .and_then(|value| value["revision"].as_u64())
        };
        assert_eq!(revision(), Some(1));
        let start = rig.admit(&spawn_args("w", "failed"), false, false).expect("decides");
        rig.write_team(|team| team.instructions = "changed".into());
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| panic!("no approval after a failed reserve"),
        );
        assert!(matches!(result, AutoResult::Failed(_)));
        assert_eq!(rig.workers.lock().unwrap().tasks.finished(&rig.space).len(), 1);
        assert_eq!(revision(), Some(2), "the failed task is listed");
        assert_eq!(revision(), Some(2), "nothing changed");
    }

    #[test]
    fn three_starts_failing_between_reserve_and_approve_leave_every_slot_free() {
        let rig = AutoRig::new(Approval::Always);
        for i in 0..3u32 {
            let args = spawn_args(&format!("w{i}"), &format!("r{i}"));
            let start = rig.admit(&args, false, false).expect("decides");
            let team_path = rig.team_path.clone();
            let result = auto_start_with(
                &rig.workers,
                &start,
                None,
                |start| rig.reserve_real(start),
                |start, _| {
                    let mut team = team_store::load(&team_path)?;
                    team.revision += 1;
                    let host = rig.workers.lock().unwrap();
                    let valid = host.coordinators.get(&rig.space).filter(|c| c.live);
                    delegation::auto_guard(start, &team, valid)?;
                    Ok(json!({}))
                },
            );
            assert!(matches!(result, AutoResult::Failed(_)));
        }
        let host = rig.workers.lock().unwrap();
        assert!(host.tickets.is_empty(), "failed reservations leave no ticket");
        drop(host);
        assert!(rig.can_reserve_four(), "all four slots are free again");
    }

    #[test]
    fn coordinator_stopped_replaced_or_allowance_ended_before_reserve_starts_nothing() {
        // Stopped in "always".
        let rig = AutoRig::new(Approval::Always);
        let start = rig.admit(&spawn_args("w", "r"), false, false).expect("decides");
        rig.workers.lock().unwrap().coordinators.get_mut(&rig.space).unwrap().live = false;
        let approve = std::cell::Cell::new(false);
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| {
                approve.set(true);
                Ok(json!({}))
            },
        );
        assert!(matches!(result, AutoResult::Failed(_)));
        assert!(!approve.get());
        assert!(rig.workers.lock().unwrap().live.is_empty());

        // Replaced by another valid coordinator.
        let rig = AutoRig::new(Approval::Always);
        let start = rig.admit(&spawn_args("w", "r"), false, false).expect("decides");
        {
            let mut host = rig.workers.lock().unwrap();
            host.coordinators.insert(
                rig.space.clone(),
                delegation::tests::coordinator(rig.meta.orchestration.unwrap().activation_epoch, true, 9),
            );
        }
        let approve = std::cell::Cell::new(false);
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| {
                approve.set(true);
                Ok(json!({}))
            },
        );
        assert!(matches!(result, AutoResult::Failed(_)));
        assert!(!approve.get());
        assert!(rig.workers.lock().unwrap().live.is_empty());

        // Allowance ended between the decision and Reserve.
        let rig = AutoRig::new(Approval::Ask);
        rig.install_allowance("claude", None);
        let start = rig.admit(&spawn_args("w", "r"), false, false).expect("decides");
        rig.workers.lock().unwrap().coordinators.get_mut(&rig.space).unwrap().allow = None;
        let approve = std::cell::Cell::new(false);
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| {
                approve.set(true);
                Ok(json!({}))
            },
        );
        assert!(matches!(result, AutoResult::Asked));
        assert!(!approve.get());
        assert!(rig.workers.lock().unwrap().live.is_empty());
        assert!(
            rig.workers.lock().unwrap().coordinators[&rig.space].proposals[&start.proposal_id]
                .member
                .is_some(),
            "an allowance failure keeps the proposal"
        );

        // Team revision changed between the decision and Reserve.
        let rig = AutoRig::new(Approval::Always);
        let start = rig.admit(&spawn_args("w", "r"), false, false).expect("decides");
        rig.write_team(|team| team.instructions = "changed".into());
        assert_eq!(rig.reserve_real(&start).unwrap_err(), "stale_context");
        let approve = std::cell::Cell::new(false);
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| {
                approve.set(true);
                Ok(json!({}))
            },
        );
        assert!(matches!(result, AutoResult::Failed(_)));
        assert!(!approve.get());
        assert!(rig.workers.lock().unwrap().live.is_empty());

        // With the coordinator gone, nothing goes back to the bar.
        let rig = AutoRig::new(Approval::Ask);
        rig.install_allowance("claude", None);
        let start = rig.admit(&spawn_args("w", "r"), false, false).expect("decides");
        rig.workers.lock().unwrap().coordinators.get_mut(&rig.space).unwrap().live = false;
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| panic!("Reserve must refuse a gone coordinator"),
        );
        assert!(matches!(result, AutoResult::Asked));
        assert!(!rig
            .workers
            .lock()
            .unwrap()
            .coordinators[&rig.space]
            .proposals
            .contains_key(&start.proposal_id));
    }

    #[test]
    fn the_same_request_id_answers_claimed_after_expiry_and_settings_save_and_starts_nothing() {
        let rig = AutoRig::new(Approval::Always);
        let args = spawn_args("w", "same-id");
        let start = rig.admit(&args, false, false).expect("decides");
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |_| Ok(json!({"approvalId":"approval-fake"})),
            |_, _| Ok(json!({})),
        );
        assert!(matches!(result, AutoResult::Started));
        let team = rig.team();
        let mut host = rig.workers.lock().unwrap();
        let c = host.coordinators.get_mut(&rig.space).unwrap();
        // After the ten-minute proposal window.
        c.proposals.get_mut(&start.proposal_id).unwrap().until = 0;
        let (answer, fresh) = c
            .submit_agent(&args, &team, &rig.settings, || {
                panic!("a known request is answered before capacity")
            })
            .unwrap();
        assert_eq!(answer["status"], "claimed");
        assert!(!fresh);
        // After saveSettings cleared every proposal.
        host.settings_saved(&rig.space, true);
        let c = host.coordinators.get_mut(&rig.space).unwrap();
        assert!(c.proposals.is_empty());
        let (answer, fresh) = c
            .submit_agent(&args, &team, &rig.settings, || {
                panic!("a known request is answered before capacity")
            })
            .unwrap();
        assert_eq!(answer["status"], "claimed");
        assert!(!fresh);
        let changed = json!({"name":"w","provider":"claude","brief":"different","requestId":"same-id"});
        assert_eq!(
            c.submit_agent(&changed, &team, &rig.settings, || None).unwrap_err(),
            "request_conflict"
        );
    }

    #[test]
    fn switching_to_ask_does_not_stop_a_start_already_decided() {
        let rig = AutoRig::new(Approval::Always);
        let start = rig.admit(&spawn_args("w", "r"), false, false).expect("decides");
        team_store::set_approval(&rig.team_path, Approval::Ask).unwrap();
        let approved = std::cell::Cell::new(false);
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |start, _| {
                let team = rig.team();
                let host = rig.workers.lock().unwrap();
                let valid = host
                    .coordinators
                    .get(&rig.space)
                    .filter(|c| c.eligible(&rig.meta, &team, true));
                delegation::auto_guard(start, &team, valid)?;
                approved.set(true);
                Ok(json!({}))
            },
        );
        assert!(matches!(result, AutoResult::Started));
        assert!(approved.get(), "the decided start still goes on in ask mode");
    }

    #[test]
    fn a_worker_that_reports_in_the_gap_is_not_ended() {
        let mut rig = AutoRig::new(Approval::Ask);
        let program = rig._dir.path().join(if cfg!(windows) { "codex.exe" } else { "codex" });
        std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
        let command = format!("'{}' --search", program.display());
        let patch = json!({"cliAgents":{"stored":{"overrides":{"codex":{"command":command}}}}});
        rig.settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        rig.install_allowance("codex", None);
        let root = rig.meta.root.clone().unwrap_or_default();
        {
            let mut host = rig.workers.lock().unwrap();
            let mut run = live(&rig.space);
            run.coordinator = Some(2);
            run.epoch = rig.epoch;
            run.provider = "codex".into();
            run.name = "alpha".into();
            run.owner_session = rig.host_session();
            run.report = None;
            run.complete = false;
            run.talk = continuation::Talk::new(&root, crate::modules::pty::worker::Ended::fake(false));
            run.talk.seen("s-0");
            host.live.insert("run-1".into(), run);
        }
        let args = json!({
            "name":"alpha-next","provider":"codex","brief":"next","requestId":"next",
            "origin":"run-1"
        });
        let start = rig
            .admit(&args, false, false)
            .expect("the busy follow-up fits the allowance first");
        rig.workers.lock().unwrap().live.get_mut("run-1").unwrap().report = Some("done".into());
        let approve = std::cell::Cell::new(false);
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| {
                approve.set(true);
                Ok(json!({}))
            },
        );
        assert!(matches!(result, AutoResult::Asked));
        assert!(!approve.get());
        let host = rig.workers.lock().unwrap();
        assert!(host.live.contains_key("run-1"), "the old process is not ended");
        assert!(host.live.get("run-1").unwrap().report.is_some());
        assert!(host.coordinators[&rig.space].allow.is_none(), "the allowance ended");
        assert!(host.coordinators[&rig.space].proposals[&start.proposal_id].member.is_some());
    }

    #[test]
    fn a_worker_and_an_unbound_terminal_get_nothing_in_always() {
        let rig = AutoRig::new(Approval::Always);
        let mut host = rig.workers.lock().unwrap();
        let mut run = live(&rig.space);
        run.pane = 9;
        run.pty = 9;
        run.coordinator = Some(2);
        host.live.insert("run-1".into(), run);
        assert!(delegation::matching_worker(&mut host.live, 9, 9, |_| true).is_some());
        for op in ["agent_spawn", "agent_assign", "task_create"] {
            assert!(!delegation::worker_op_supported(op), "{op}");
        }
        assert!(delegation::worker_op_supported("task_report"));
        // The terminal bound as coordinator is pane 1 / pty 2.
        assert_eq!(
            delegation::coordinator_for_caller(&mut host.coordinators, &rig.space, 5, 6)
                .err()
                .unwrap(),
            "permission_denied"
        );
    }

    #[test]
    fn nothing_starts_after_a_reload_in_always() {
        let rig = AutoRig::new(Approval::Always);
        let mut reloaded = Workers::default();
        assert_eq!(rig.team().approval_mode(), Approval::Always, "the mode is kept");
        assert_eq!(
            delegation::coordinator_for_caller(&mut reloaded.coordinators, &rig.space, 1, 2)
                .err()
                .unwrap(),
            "permission_denied",
            "a reloaded Space has no bound coordinator until a person starts one"
        );
        assert!(reloaded.live.is_empty());
    }

    #[test]
    fn end_allow_and_unbind_end_the_allowance() {
        let rig = AutoRig::new(Approval::Ask);
        rig.install_allowance("claude", None);
        let assign = Permissions::none().allow(Permission::Assign);
        {
            let mut host = rig.workers.lock().unwrap();
            assert_eq!(
                host.end_allow(&rig.space, Permissions::none()).unwrap_err(),
                "permission denied"
            );
            assert!(host.coordinators[&rig.space].allow.is_some());
            host.end_allow(&rig.space, assign).unwrap();
            assert!(host.coordinators[&rig.space].allow.is_none());
        }
        rig.install_allowance("claude", None);
        {
            let mut host = rig.workers.lock().unwrap();
            assert_eq!(
                host.unbind(&rig.space, false, true).unwrap_err(),
                "permission denied"
            );
            assert!(host.coordinators.contains_key(&rig.space));
            assert_eq!(
                host.unbind(&rig.space, true, false).unwrap_err(),
                "MCP disabled"
            );
            assert!(host.coordinators.contains_key(&rig.space));
            host.unbind(&rig.space, true, true).unwrap();
            assert!(!host.coordinators.contains_key(&rig.space));
            assert!(!host.coordinators.contains_key(&rig.space), "allowance goes with the binding");
        }
    }

    fn allowance_attached_setup() -> (Workers, Workspace, SpaceScope, String) {
        let (mut workers, model, scope, ids) = two_live_workers();
        let space = scope.space_id.clone();
        let run = &workers.live[&ids[0]];
        let mut c = delegation::tests::coordinator(5, true, 2);
        c.tab = run.tab;
        c.pane = run.pane;
        c.pty = run.pty;
        c.allow = Some(allow::Allowance {
            id: 1,
            providers: vec![("claude".into(), "fp".into())],
            team_revision: 1,
            root: String::new(),
            at_once: 3,
            total: 10,
            used: 0,
            active: 0,
            caller: allow::CallerProof::Desktop("main".into()),
            session: "sess".into(),
            rights: auto_perms(),
        });
        workers.coordinators.insert(space.clone(), c);
        (workers, model, scope, ids[0].clone())
    }

    #[test]
    fn a_private_or_moved_tab_ends_the_allowance() {
        // A private tab.
        let (mut workers, mut model, scope, run_id) = allowance_attached_setup();
        let meta = model
            .spaces()
            .iter()
            .find(|s| s.meta.id == scope.space_id)
            .unwrap()
            .meta
            .clone();
        let owner = meta.terminal_window().to_owned();
        let tab_id = workers.live[&run_id].tab;
        let attached = |c: &delegation::Coordinator, model: &Workspace, meta: &SpaceMeta| {
            c.attached_to(model, meta, Some(owner.as_str()))
        };
        assert!(attached(&workers.coordinators[&scope.space_id], &model, &meta));
        {
            let tab = model.spaces_mut()[0]
                .tabs
                .iter_mut()
                .find(|t| t.id == tab_id)
                .unwrap();
            let TabKind::Terminal(terminal) = &mut tab.kind else {
                panic!("worker tab must be a terminal");
            };
            terminal.private = true;
        }
        {
            let c = workers.coordinators.get_mut(&scope.space_id).unwrap();
            assert!(!attached(c, &model, &meta));
            assert!(c.set_live(false, &scope.space_id, "coordinator_ended"));
            assert!(c.allow.is_none());
        }

        // A moved tab.
        let (mut workers, mut model, scope, run_id) = allowance_attached_setup();
        let meta = model
            .spaces()
            .iter()
            .find(|s| s.meta.id == scope.space_id)
            .unwrap()
            .meta
            .clone();
        let owner = meta.terminal_window().to_owned();
        let tab_id = workers.live[&run_id].tab;
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "B".into(),
                    root: None,
                    env: WorkspaceEnv::Local,
                },
                2.,
            )
            .unwrap();
        let target = model.active_id().unwrap().to_owned();
        model
            .apply(WorkspaceCommand::MoveTab { tab_id, target_space_id: target }, 3.)
            .unwrap();
        let c = workers.coordinators.get_mut(&scope.space_id).unwrap();
        assert!(!c.attached_to(&model, &meta, Some(owner.as_str())));
        assert!(c.set_live(false, &scope.space_id, "coordinator_ended"));
        assert!(c.allow.is_none());
    }

    #[test]
    fn orchestration_off_ends_the_allowance() {
        use tyller_state::workspace::WorkspaceCommand;
        let mut rig = AutoRig::new(Approval::Ask);
        rig.install_allowance("claude", None);
        let team = rig.team();
        let meta = rig.meta.clone();
        {
            let host = rig.workers.lock().unwrap();
            let c = &host.coordinators[&rig.space];
            assert!(c.eligible(&meta, &team, true));
        }
        let now = meta.orchestration.unwrap_or_default();
        rig.model
            .apply(
                WorkspaceCommand::SetOrchestration {
                    space_id: rig.space.clone(),
                    enabled: false,
                    expected_revision: now.revision,
                    activation_epoch: now.activation_epoch,
                },
                3.0,
            )
            .unwrap();
        let off = rig
            .model
            .spaces()
            .iter()
            .find(|s| s.meta.id == rig.space)
            .unwrap()
            .meta
            .clone();
        let mut host = rig.workers.lock().unwrap();
        let c = host.coordinators.get_mut(&rig.space).unwrap();
        assert!(!c.eligible(&off, &team, true));
        assert!(c.deactivate().is_some(), "the allowance ends with the binding");
        assert!(c.allow.is_none());
    }

    #[test]
    fn the_whole_task_life_runs_through_the_real_host_operations() {
        use super::super::task_list::{Status, WorkerEvent};
        let (mut host, scope, space, _path, _dir) = task_host();
        let now = clock();
        let team = delegation::tests::role_less_team();
        let settings = super::super::worker_request::tests::settings("--safe");
        host.coordinators
            .insert(space.clone(), delegation::tests::coordinator(1, true, 2));

        let created = host
            .tasklists
            .agent_create(&space, 7, 1, "create-1", "Fix CSV import", "Read the parser first", now)
            .unwrap();
        assert_eq!((created.id, created.revision, created.status), (1, 1, Status::Planned));

        let args = json!({
            "name":"backend","provider":"claude","brief":"Write tests","requestId":"spawn-1",
            "task": created.id
        });
        let task_id = delegation::resolve_proposal_task(
            &mut host.tasklists,
            &host.coordinators[&space],
            &space,
            "agent_spawn",
            &args,
            None,
            now,
        )
        .unwrap()
        .unwrap()
        .0;
        assert_eq!(task_id, created.id);
        let mut request = args.clone();
        request["task"] = json!(task_id);
        let proposed = host
            .coordinators
            .get_mut(&space)
            .unwrap()
            .propose(&request, &team, &settings)
            .unwrap();
        assert_eq!(proposed["status"], "pending_review");
        let proposal_id = proposed["proposalId"].as_str().unwrap().to_owned();
        host.coordinators
            .get_mut(&space)
            .unwrap()
            .claim(&[proposal_id], &team, now)
            .unwrap();

        let run_id = "run-1".to_owned();
        host.tasklists
            .start_run(&space, Some(task_id), &run_id, "Write tests", false, now + 1)
            .unwrap();
        let mut run = live(&space);
        run.title = "Write tests".into();
        run.name = "backend".into();
        run.coordinator = Some(2);
        host.live.insert(run_id.clone(), run);
        assert_eq!(
            host.tasklists.task(&space, task_id).unwrap().status,
            Status::InProgress
        );

        host.tasklists.run_event(
            &space,
            &run_id,
            "Write tests",
            WorkerEvent::Progress { run: run_id.clone() },
            true,
            now + 2,
        );
        assert_eq!(
            host.tasklists.task(&space, task_id).unwrap().status,
            Status::InProgress
        );

        host.live
            .get_mut(&run_id)
            .unwrap()
            .set_report_state("which format?", None, Some("question"));
        host.tasklists.link_run(&space, &run_id, "Write tests", now + 3);
        let shown = host.snapshot(&host_view(&scope));
        assert_eq!(shown["tasks"][0]["status"], "needs_you");
        assert_eq!(shown["tasks"][0]["stored"], "in_progress");
        assert_eq!(shown["tasks"][0]["reason"], "question");
        let assign = Permissions::none().allow(Permission::Assign);
        assert_eq!(host.waiting(&space, Some(("s", assign))), 1);
        assert!(host.live.get_mut(&run_id).unwrap().answered());
        let answered = host.snapshot(&host_view(&scope));
        assert_eq!(answered["tasks"][0]["status"], "in_progress");
        assert!(answered["tasks"][0].get("reason").is_none());
        assert_eq!(host.waiting(&space, Some(("s", assign))), 0);

        host.live
            .get_mut(&run_id)
            .unwrap()
            .inbox
            .send("coordinator", &run_id, "msg-1", "use RFC 4180", None, None)
            .unwrap();
        host.live
            .get_mut(&run_id)
            .unwrap()
            .set_report_state("using RFC 4180", None, None);
        host.tasklists.run_event(
            &space,
            &run_id,
            "Write tests",
            WorkerEvent::Progress { run: run_id.clone() },
            true,
            now + 4,
        );
        let resumed = host.snapshot(&host_view(&scope));
        assert_eq!(resumed["tasks"][0]["status"], "in_progress");
        assert!(resumed["tasks"][0].get("reason").is_none());
        assert_eq!(host.waiting(&space, Some(("s", assign))), 0);

        host.live
            .get_mut(&run_id)
            .unwrap()
            .set_report_state("done", None, Some("done"));
        host.tasklists.run_event(
            &space,
            &run_id,
            "Write tests",
            WorkerEvent::ReportedDone { run: run_id.clone() },
            true,
            now + 5,
        );
        let reported = host.tasklists.task(&space, task_id).unwrap();
        assert_eq!((reported.status, reported.note.as_str()), (Status::Waiting, "Reported, coordinator checks it"));
        assert!(allow::finished_own(&host.live, 2, &space, 5, "sess"));

        host.live.get_mut(&run_id).unwrap().complete = true;
        host.tasklists
            .complete_run(&space, &run_id, &host.live, now + 6);
        let done = host.tasklists.task(&space, task_id).unwrap();
        assert_eq!(done.status, Status::Done);
        assert_eq!(done.note, "", "a note Tyller wrote is cleared on Done");
    }

    #[test]
    fn the_person_cancels_a_running_task_with_and_without_stopping() {
        use super::super::task_list::Status;
        let (mut host, scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host.tasklists.create(&space, "Build backend", "", now).unwrap();
        host.tasklists
            .start_run(&space, Some(task.id), "run-1", "Build backend", false, now)
            .unwrap();
        let mut run = live(&space);
        run.title = "Build backend".into();
        run.coordinator = Some(2);
        host.live.insert("run-1".into(), run);
        let revision = host.tasklists.task(&space, task.id).unwrap().revision;
        let assign = Permissions::none().allow(Permission::Assign);
        let with_stop = assign.allow(Permission::Stop);
        let assign_view = HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: 5,
            permissions: assign,
            now_ms: 0,
        };
        let stop_view = HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: 5,
            permissions: with_stop,
            now_ms: 0,
        };
        assert_eq!(
            host.set_task_status(&assign_view, task.id, revision, Status::Canceled, false, now, |_| Ok(()))
                .unwrap_err(),
            "worker_running"
        );
        assert_eq!(
            host.set_task_status(&assign_view, task.id, revision, Status::Canceled, true, now, |_| Ok(()))
                .unwrap_err(),
            "permission denied"
        );
        assert_eq!(
            host.set_task_status(
                &stop_view,
                task.id,
                revision + 1,
                Status::Canceled,
                true,
                now,
                |_| Ok(())
            )
            .unwrap_err(),
            "stale_context"
        );
        let mut stopped = false;
        host.set_task_status(&stop_view, task.id, revision, Status::Canceled, true, now, |_| {
            stopped = true;
            Ok(())
        })
        .unwrap();
        assert!(stopped);
        assert_eq!(
            host.tasklists.task(&space, task.id).unwrap().status,
            Status::Canceled
        );
        assert!(!host.live.contains_key("run-1"));

        let second = host.tasklists.create(&space, "Ours", "", now + 10).unwrap();
        host.tasklists
            .start_run(&space, Some(second.id), "run-2", "Ours", false, now + 10)
            .unwrap();
        let mut taken = live(&space);
        taken.title = "Ours".into();
        taken.coordinator = Some(2);
        taken.manual = true;
        taken.taken_over = true;
        host.live.insert("run-2".into(), taken);
        let revision = host.tasklists.task(&space, second.id).unwrap().revision;
        let mut stopped = false;
        host.set_task_status(&assign_view, second.id, revision, Status::Canceled, false, now + 10, |_| {
            stopped = true;
            Ok(())
        })
        .unwrap();
        assert!(!stopped, "a taken-over worker is not stopped");
        assert!(host.live.contains_key("run-2"), "its terminal stays open");
        assert_eq!(
            host.tasklists.task(&space, second.id).unwrap().status,
            Status::Canceled
        );
    }

    #[test]
    fn closing_a_task_closes_its_question_and_withdraws_its_open_proposal() {
        use super::super::task_list::Status;
        let (mut host, scope, space, _path, _dir) = task_host();
        let now = clock();
        let team = delegation::tests::role_less_team();
        let settings = super::super::worker_request::tests::settings("--safe");
        let c = delegation::tests::coordinator(1, true, 2);
        host.coordinators.insert(space.clone(), c);
        let task = host.tasklists.create(&space, "Check logs", "", now).unwrap();
        host.tasklists
            .start_run(&space, Some(task.id), "run-1", "Check logs", false, now)
            .unwrap();
        let mut run = live(&space);
        run.title = "Check logs".into();
        run.coordinator = Some(2);
        run.set_report_state("which log?", None, Some("question"));
        host.live.insert("run-1".into(), run);
        let args = json!({
            "name":"reader","provider":"claude","brief":"Read logs","requestId":"p-1","task":task.id
        });
        let proposed = host
            .coordinators
            .get_mut(&space)
            .unwrap()
            .propose(&args, &team, &settings)
            .unwrap();
        assert_eq!(proposed["status"], "pending_review");
        let revision = host.tasklists.task(&space, task.id).unwrap().revision;
        let view = HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: 5,
            permissions: Permissions::none().allow(Permission::Assign),
            now_ms: 0,
        };
        host.set_task_status(&view, task.id, revision, Status::Done, false, now, |_| Ok(()))
            .unwrap();
        let task = host.tasklists.task(&space, task.id).unwrap();
        assert_eq!(task.status, Status::Done);
        assert_eq!(
            host.coordinators[&space].proposals.len(),
            0,
            "the task's open proposal is withdrawn"
        );
        assert_eq!(
            host.live[&"run-1".to_string()].report_state,
            None,
            "its question is closed"
        );
        assert!(host.live.contains_key("run-1"), "an open worker is not stopped");
    }

    #[test]
    fn the_list_reply_carries_one_task_per_status() {
        use super::super::task_list::{Change, Status};
        let (mut host, scope, space, _path, _dir) = task_host();
        let _ = host.tasklists.create(&space, "Planned work", "", 100).unwrap();
        let running = host.tasklists.create(&space, "Running work", "", 110).unwrap();
        let waiting = host.tasklists.create(&space, "Waiting work", "", 120).unwrap();
        let needs = host.tasklists.create(&space, "Needs work", "", 130).unwrap();
        let done = host.tasklists.create(&space, "Done work", "", 140).unwrap();
        let canceled = host.tasklists.create(&space, "Canceled work", "", 150).unwrap();
        host.tasklists
            .start_run(&space, Some(running.id), "run-2", "Running work", false, 111)
            .unwrap();
        host.tasklists
            .agent_update(
                &space,
                7,
                waiting.id,
                1,
                Change {
                    status: Some(Status::Waiting),
                    note: Some("Waiting for review".into()),
                    ..Default::default()
                },
                super::super::task_list::WorkerView::default(),
                121,
            )
            .unwrap();
        host.tasklists
            .update_person(
                &space,
                needs.id,
                1,
                Change {
                    status: Some(Status::NeedsYou),
                    note: Some("Which file?".into()),
                    ..Default::default()
                },
                131,
            )
            .unwrap();
        host.tasklists
            .update_person(
                &space,
                done.id,
                1,
                Change { status: Some(Status::Done), ..Default::default() },
                141,
            )
            .unwrap();
        host.tasklists
            .update_person(
                &space,
                canceled.id,
                1,
                Change { status: Some(Status::Canceled), ..Default::default() },
                151,
            )
            .unwrap();
        let snapshot = host.snapshot(&host_view(&scope));
        assert_eq!(snapshot["canSetStatus"], json!(true));
        assert_eq!(
            snapshot["tasks"],
            json!([
                {"id":1,"title":"Planned work","status":"planned","stored":"planned","note":"","setBy":"agent","revision":1,"runs":[],"createdAt":100,"updatedAt":100},
                {"id":2,"title":"Running work","status":"in_progress","stored":"in_progress","note":"","setBy":"tyller","revision":2,"runs":["run-2"],"createdAt":110,"updatedAt":111},
                {"id":3,"title":"Waiting work","status":"waiting","stored":"waiting","note":"Waiting for review","setBy":"agent","revision":2,"runs":[],"createdAt":120,"updatedAt":121},
                {"id":4,"title":"Needs work","status":"needs_you","stored":"needs_you","note":"Which file?","setBy":"person","revision":2,"runs":[],"createdAt":130,"updatedAt":131},
                {"id":5,"title":"Done work","status":"done","stored":"done","note":"","setBy":"person","revision":2,"runs":[],"createdAt":140,"updatedAt":141},
                {"id":6,"title":"Canceled work","status":"canceled","stored":"canceled","note":"","setBy":"person","revision":2,"runs":[],"createdAt":150,"updatedAt":151}
            ])
        );
        let denied = HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: 5,
            permissions: Permissions::none(),
            now_ms: 0,
        };
        assert_eq!(host.snapshot(&denied)["canSetStatus"], json!(false));
    }

    #[test]
    fn waiting_counts_a_task_once_without_a_coordinator_and_never_twice() {
        use super::super::task_list::{Change, Status};
        let (mut host, scope, space, _path, _dir) = task_host();
        let now = clock();
        let team = delegation::tests::role_less_team();
        let settings = super::super::worker_request::tests::settings("--safe");
        let stored = host.tasklists.create(&space, "Stored", "", now).unwrap();
        host.tasklists
            .update_person(
                &space,
                stored.id,
                1,
                Change {
                    status: Some(Status::NeedsYou),
                    ..Default::default()
                },
                now,
            )
            .unwrap();
        let assign = Permissions::none().allow(Permission::Assign);
        assert_eq!(host.waiting(&space, Some(("s", assign))), 1);
        assert_eq!(host.waiting(&space, Some(("s", Permissions::none()))), 0);
        assert_eq!(host.waiting(&space, None), 1);
        assert_eq!(
            host.snapshot(&host_view(&scope))["tasks"][0]["status"],
            "needs_you"
        );

        host.coordinators
            .insert(space.clone(), delegation::tests::coordinator(1, true, 2));
        let shared = host.tasklists.create(&space, "Two reasons", "", now).unwrap();
        host.tasklists
            .start_run(&space, Some(shared.id), "run-2", "Two reasons", false, now)
            .unwrap();
        let mut run = live(&space);
        run.title = "Two reasons".into();
        run.coordinator = Some(2);
        run.set_report_state("why?", None, Some("question"));
        host.live.insert("run-2".into(), run);
        let args = json!({
            "name":"probe","provider":"claude","brief":"Probe","requestId":"p-2","task":shared.id
        });
        host.coordinators
            .get_mut(&space)
            .unwrap()
            .propose(&args, &team, &settings)
            .unwrap();
        let assign_approve = assign.allow(Permission::Approve);
        let stored_count = 1;
        assert_eq!(host.waiting(&space, Some(("s", assign_approve))), stored_count + 1);
        assert_eq!(host.waiting(&space, Some(("s", assign))), stored_count + 1);
        assert_eq!(host.waiting(&space, Some(("s", Permissions::none()))), 0);
        let snapshot = host.snapshot(&host_view(&scope));
        let item = snapshot["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|task| task["id"] == json!(shared.id))
            .unwrap();
        assert_eq!(item["status"], "needs_you");
        assert_eq!(item["stored"], "in_progress");
        assert!(item["reason"].as_str().is_some());
    }

    #[test]
    fn a_reported_file_opens_while_the_run_lives_and_after_it_ended() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        std::fs::create_dir_all(root.join("out")).unwrap();
        for file in ["root/out/result.txt", "root/secret.txt", "outside.txt"] {
            std::fs::write(dir.path().join(file), "ok").unwrap();
        }
        let root = root.to_str().unwrap();
        let mut host = Workers::default();
        let mut run = live("space");
        run.set_report("done", Some(result_file(root, "out/result.txt").unwrap()));
        host.live.insert("run".into(), run);
        let open = |host: &Workers, space: &str, root: &str, path: &str| {
            host.reported_file(space, root, "run", path)
        };
        let expected = resolve_in_root(root, "out/result.txt").unwrap();
        for ended in [false, true] {
            if ended {
                host.leave("run", None);
            }
            assert_eq!(open(&host, "space", root, "out/result.txt"), Ok(expected.clone()));
            for path in ["secret.txt", "../outside.txt", expected.as_str()] {
                assert_eq!(open(&host, "space", root, path), Err("permission denied".into()));
            }
        }
        assert_eq!(open(&host, "other", root, "out/result.txt"), Err("stale_context".into()));
        std::fs::remove_file(&expected).unwrap();
        assert_eq!(open(&host, "space", root, "out/result.txt"), Err("not_found".into()));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("outside.txt"), &expected).unwrap();
            assert_eq!(
                open(&host, "space", root, "out/result.txt"),
                Err("permission_denied".into())
            );
        }
    }

    #[test]
    fn a_brief_tyller_is_typing_is_not_the_persons_move() {
        let (mut host, scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host.tasklists.create(&space, "Typing", "", now).unwrap();
        host.tasklists
            .start_run(&space, Some(task.id), "run", "Typing", false, now)
            .unwrap();
        host.live.insert(
            "run".into(),
            Live { paste: Some("do it".into()), paste_state: Some("typing"), ..live(&space) },
        );
        // The panel's list, the count on the button and what agent_wait reads.
        let shown = |host: &Workers| {
            let panel = host.snapshot(&host_view(&scope))["tasks"][0].clone();
            let agent = tasks::agent_list_json(&space, &host.tasklists, &host.live, None, clock())
                ["tasks"][0]
                .clone();
            assert_eq!(panel["status"], agent["status"]);
            assert_eq!(panel["reason"], agent["reason"]);
            (panel["status"].clone(), panel["reason"].clone(), host.waiting(&space, None))
        };
        assert_eq!(shown(&host), (json!("in_progress"), Value::Null, 0));
        for result in [
            TypeBrief::NotReady,
            TypeBrief::Question,
            TypeBrief::Typed,
            TypeBrief::Pasted,
            TypeBrief::Stopped,
        ] {
            host.live.get_mut("run").unwrap().type_result(result);
            assert_eq!(shown(&host), (json!("needs_you"), json!("brief"), 1), "{result:?}");
        }
        host.live.get_mut("run").unwrap().type_result(TypeBrief::Sent);
        assert_eq!(shown(&host), (json!("in_progress"), Value::Null, 0));
    }

    #[test]
    fn finished_reach_keeps_only_runs_still_in_the_finished_list() {
        let mut host = Workers::default();
        let now = clock();
        for i in 0..51u32 {
            let id = format!("r{i}");
            let mut run = live("space");
            run.reach_tools = true;
            run.reach_since = now;
            run.pty = 100 + i;
            host.live.insert(id.clone(), run);
            host.leave(&id, None);
        }
        assert_eq!(host.tasks.finished("space").len(), 50);
        assert!(!host.finished_reach.is_empty());
        assert!(!host.finished_reach.contains_key("r0"), "a dropped run is removed");
        assert!(host.finished_reach.contains_key("r50"));
        host.clear_tasks("space", Permissions::none().allow(Permission::Assign))
            .unwrap();
        assert!(host.finished_reach.is_empty());
    }

    #[test]
    fn a_done_report_counts_as_finished_for_the_allowance_limit() {
        let mut run = live("space");
        run.coordinator = Some(2);
        run.epoch = 5;
        run.owner_session = "host-session".into();
        run.report = Some("done".into());
        run.report_state = Some("done".into());
        let mut live = HashMap::from([("r".to_string(), run)]);
        assert!(allow::finished_own(&live, 2, "space", 5, "host-session"));
        live.get_mut("r").unwrap().report_state = Some("question".into());
        assert!(!allow::finished_own(&live, 2, "space", 5, "host-session"));
    }

    #[test]
    fn task_list_writes_are_taken_under_lock_and_flushed_after_release() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasklist-test.json");
        let mut host = Workers::default();
        host.ensure_tasklist("space", path.clone());
        let locked = std::sync::Mutex::new(host);
        let writes = {
            let mut guard = locked.lock().unwrap();
            guard
                .tasklists
                .agent_create("space", 1, 1, "req-1", "One", "", 10)
                .unwrap();
            assert!(!path.exists(), "no disk write while the workers lock is held");
            guard.take_task_writes()
        };
        tasks::flush(writes);
        assert!(path.exists(), "the write runs after the lock is released");
        let saved: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["tasks"][0]["title"], json!("One"));
        assert_eq!(saved["tasks"][0]["id"], json!(1));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
    }

    #[test]
    fn old_task_files_keep_their_format_and_import_runs_into_the_task_list() {
        use super::super::task_list::Status;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let tasks_path = super::super::team_store::tasks_path(&workspace, "space", "/root").unwrap();
        let list_path = super::super::task_list::tasklist_path(&workspace, "space", "/root").unwrap();
        assert_ne!(tasks_path, list_path);
        let old = json!({"tasks":[
            {"taskId":"old-done","title":"Old done","tabName":"a","provider":"codex","state":"done","startedAt":10,"endedAt":20},
            {"taskId":"old-stopped","title":"Old stopped","tabName":"b","provider":"codex","state":"stopped","startedAt":11,"endedAt":21},
            {"taskId":"old-failed","title":"Old failed","tabName":"c","provider":"codex","state":"failed","startedAt":12,"endedAt":22},
            {"taskId":"old-ended","title":"Old ended","tabName":"d","provider":"codex","state":"ended","startedAt":13,"endedAt":23},
            {"taskId":"old-unknown","title":"Old unknown","tabName":"e","provider":"codex","state":"unknown","startedAt":14,"endedAt":24}
        ]});
        let bytes = serde_json::to_vec(&old).unwrap();
        std::fs::write(&tasks_path, &bytes).unwrap();
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields, rename_all = "camelCase")]
        #[allow(dead_code)]
        struct OldTask {
            task_id: String,
            title: String,
            tab_name: String,
            provider: String,
            #[serde(default)]
            model: Option<String>,
            #[serde(default)]
            role: Option<String>,
            state: String,
            #[serde(default)]
            report: Option<String>,
            #[serde(default)]
            artifact: Option<String>,
            started_at: u64,
            ended_at: u64,
        }
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct OldFile {
            tasks: Vec<OldTask>,
        }
        assert_eq!(serde_json::from_slice::<OldFile>(&bytes).unwrap().tasks.len(), 5);
        let mut host = Workers::default();
        host.tasks.ensure("space", tasks_path.clone());
        host.ensure_tasklist("space", list_path.clone());
        let tasks = host.tasklists.tasks("space");
        assert_eq!(tasks.len(), 5);
        let find = |title: &str| tasks.iter().find(|task| task.title == title).unwrap();
        assert_eq!(find("Old done").status, Status::Done);
        assert_eq!(find("Old stopped").status, Status::Canceled);
        assert_eq!(find("Old stopped").note, "");
        assert_eq!(find("Old failed").status, Status::Canceled);
        assert_eq!(find("Old failed").note, "Failed");
        assert_eq!(find("Old ended").note, "Result unknown");
        assert_eq!(find("Old unknown").note, "Result unknown");
        let writes = host.take_task_writes();
        assert!(writes.iter().any(|(path, _)| path == &list_path));
        assert!(!writes.iter().any(|(path, _)| path == &tasks_path));
        tasks::flush(writes);
        assert_eq!(std::fs::read(&tasks_path).unwrap(), bytes, "the old file is untouched");
        assert!(path_exists(&list_path));
        let mut reloaded = Workers::default();
        reloaded.tasks.ensure("space", tasks_path.clone());
        reloaded.ensure_tasklist("space", list_path.clone());
        assert_eq!(reloaded.tasklists.tasks("space").len(), 5, "import is repeatable");

        let mut run = live("space");
        run.title = "Newest run".into();
        host.live.insert("r-new".into(), run);
        host.leave("r-new", None);
        let writes = host.take_task_writes();
        tasks::flush(writes);
        let old_now: OldFile =
            serde_json::from_slice(&std::fs::read(&tasks_path).unwrap()).unwrap();
        assert!(old_now.tasks.iter().any(|task| task.task_id == "r-new"));
        assert_eq!(old_now.tasks.len(), 6);

        let mut final_load = Workers::default();
        final_load.tasks.ensure("space", tasks_path);
        final_load.ensure_tasklist("space", list_path);
        assert_eq!(final_load.tasklists.tasks("space").len(), 6, "import is repeatable");
    }

    #[test]
    fn an_in_progress_task_waits_after_a_restart() {
        use super::super::task_list::Status;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let tasks_path = super::super::team_store::tasks_path(&workspace, "space", "/root").unwrap();
        let list_path = super::super::task_list::tasklist_path(&workspace, "space", "/root").unwrap();
        let mut host = Workers::default();
        host.tasks.ensure("space", tasks_path.clone());
        host.ensure_tasklist("space", list_path.clone());
        let task = host.tasklists.create("space", "Long work", "", 10).unwrap();
        host.tasklists
            .start_run("space", Some(task.id), "run-1", "Long work", false, 11)
            .unwrap();
        let writes = host.take_task_writes();
        tasks::flush(writes);
        let mut reloaded = Workers::default();
        reloaded.tasks.ensure("space", tasks_path);
        reloaded.ensure_tasklist("space", list_path);
        let loaded = reloaded.tasklists.tasks("space");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].status, Status::Waiting);
        assert_eq!(loaded[0].note, "Tyller restarted, result unknown");
    }

    #[test]
    fn the_agent_task_list_returns_open_and_ten_newest_closed() {
        use super::super::task_list::{Change, Status};
        let (mut host, _scope, space, _path, _dir) = task_host();
        let mut ids = Vec::new();
        for i in 0..12u32 {
            ids.push(host.tasklists.create(&space, &format!("Task {i}"), "", 10 + u64::from(i)).unwrap().id);
        }
        for (i, id) in ids.iter().enumerate() {
            let task = host.tasklists.task(&space, *id).unwrap().clone();
            let status = if i == 0 { Status::Planned } else { Status::Done };
            host.tasklists
                .update_person(
                    &space,
                    *id,
                    task.revision,
                    Change { status: Some(status), ..Default::default() },
                    100 + i as u64,
                )
                .unwrap();
        }
        let live = HashMap::new();
        let reply = tasks::agent_list_json(&space, &host.tasklists, &live, None, 200);
        let items = reply["tasks"].as_array().unwrap();
        assert_eq!(items.len(), 11);
        assert_eq!(items[0]["id"], json!(1));
        assert_eq!(items[0]["status"], "planned");
        assert_eq!(items[0]["personRevision"], json!(0));
        let closed: Vec<u64> = items[1..]
            .iter()
            .map(|item| item["id"].as_u64().unwrap())
            .collect();
        assert_eq!(closed, vec![12, 11, 10, 9, 8, 7, 6, 5, 4, 3]);
    }

    #[test]
    fn a_spawn_without_task_creates_one_and_another_space_cannot_change_it() {
        use super::super::task_list::{Change, Status};
        let mut lists = tasks::TaskLists::default();
        let team = delegation::tests::role_less_team();
        let settings = super::super::worker_request::tests::settings("--safe");
        let space = "space";
        let mut c = delegation::tests::coordinator(1, true, 2);
        let args = json!({"name":"backend","provider":"claude","brief":"Fix the import","requestId":"old-text-spawn"});
        let id = delegation::resolve_proposal_task(
            &mut lists,
            &c,
            space,
            "agent_spawn",
            &args,
            None,
            10,
        )
        .unwrap()
        .unwrap()
        .0;
        let task = lists.task(space, id).unwrap();
        assert_eq!((task.title.as_str(), task.status), ("Fix the import", Status::Planned));
        let mut request = args.clone();
        request["task"] = json!(id);
        let proposed = c.propose(&request, &team, &settings).unwrap();
        assert_eq!(proposed["status"], "pending_review");
        let proposal = c.proposals.get(proposed["proposalId"].as_str().unwrap()).unwrap();
        assert_eq!(proposal.member.as_ref().unwrap().task, Some(id));
        let again = delegation::resolve_proposal_task(
            &mut lists,
            &c,
            space,
            "agent_spawn",
            &args,
            None,
            11,
        )
        .unwrap();
        assert_eq!(again.map(|(id, _)| id), Some(id), "the same request keeps the same task");
        assert_eq!(
            lists
                .agent_update(
                    "other",
                    1,
                    id,
                    1,
                    Change { status: Some(Status::Done), ..Default::default() },
                    super::super::task_list::WorkerView::default(),
                    12,
                )
                .unwrap_err(),
            "not_found"
        );
        assert!(lists.task("other", id).is_none());
        assert!(!delegation::worker_op_supported("task_update"));
        assert!(!delegation::worker_op_supported("task_list"));
        assert!(!delegation::worker_op_supported("task_create"));
        let closed = lists.update_person(
            space,
            id,
            1,
            Change { status: Some(Status::Canceled), ..Default::default() },
            13,
        );
        assert!(closed.is_ok());
        assert_eq!(
            delegation::resolve_proposal_task(
                &mut lists,
                &c,
                space,
                "agent_spawn",
                &json!({"name":"x","provider":"claude","brief":"y","requestId":"r2","task":id}),
                None,
                14,
            )
            .unwrap_err(),
            "task_closed"
        );
        assert_eq!(lists.tasks("other").len(), 0);
    }

    #[test]
    fn the_next_work_of_a_worker_gets_its_own_task_once_the_last_one_is_done() {
        use super::super::task_list::{Change, Status};
        let mut lists = tasks::TaskLists::default();
        let c = delegation::tests::coordinator(1, true, 2);
        let resolve = |lists: &mut tasks::TaskLists, op: &str, request: &str, origin| {
            let args = json!({"name":"a","provider":"claude","brief":request,"requestId":request});
            delegation::resolve_proposal_task(lists, &c, "space", op, &args, origin, 1)
                .map(|found| found.unwrap())
        };
        let first = lists.create("space", "one", "", 1).unwrap().id;
        lists.start_run("space", Some(first), "r1", "one", true, 2).unwrap();
        assert_eq!(lists.run_task("space", "r1"), Some(first));
        let next = |lists: &mut tasks::TaskLists| resolve(lists, "agent_assign", "two", Some("r1"));
        assert_eq!(next(&mut lists), Ok((first, false)), "a correction stays on the open task");
        let close = |lists: &mut tasks::TaskLists, status| {
            let revision = lists.task("space", first).unwrap().revision;
            let change = Change { status: Some(status), ..Default::default() };
            lists.update_person("space", first, revision, change, 3).unwrap();
        };
        close(&mut lists, Status::Canceled);
        assert_eq!(next(&mut lists), Err("task_closed".into()));
        close(&mut lists, Status::Done);
        let (second, created) = next(&mut lists).unwrap();
        assert!(created && second != first, "done stays done");
        assert_eq!(next(&mut lists), Ok((second, false)), "the same request keeps its task");
    }

    #[test]
    fn spawning_with_a_task_keeps_its_number_in_the_review_digest() {
        let dir = tempfile::tempdir().unwrap();
        let role = delegation::tests::role_less_team();
        let (settings, _program, _command) =
            super::super::worker_request::tests::named_settings(dir.path(), "claude", "--safe");
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(2),
            cli: None,
        };
        let member = |task: u32| Member {
            provider: "claude".into(),
            tab_name: "a".into(),
            brief: "do".into(),
            task: Some(task),
            ..Default::default()
        };
        let digest = |task: u32| {
            review(&scope, &role, &settings, &[member(task)], &[])
                .unwrap()
                .digest
        };
        assert_ne!(digest(1), digest(2));
        let shown = delegation::with_command(&member(3), &settings);
        assert_eq!(shown["task"], json!(3));
    }

    fn task_host() -> (Workers, SpaceScope, String, PathBuf, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let space = "space".to_owned();
        let scope = SpaceScope::new("boot", &space, "sess").unwrap();
        let tasks_path = super::super::team_store::tasks_path(&workspace, &space, "/root").unwrap();
        let list_path = super::super::task_list::tasklist_path(&workspace, &space, "/root").unwrap();
        let mut host = Workers::default();
        host.tasks.ensure(&space, tasks_path);
        host.ensure_tasklist(&space, list_path.clone());
        (host, scope, space, list_path, dir)
    }

    fn path_exists(path: &std::path::Path) -> bool {
        std::fs::metadata(path).is_ok()
    }

    #[test]
    fn agent_task_create_and_update_follow_rate_and_revision_rules() {
        use super::super::task_list::{Change, Status, WorkerView};
        let (mut host, _scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host
            .tasklists
            .agent_create(&space, 7, 1, "req-a", "Task A", "note", now)
            .unwrap();
        let again = host
            .tasklists
            .agent_create(&space, 7, 1, "req-a", "Task A", "note", now + 1)
            .unwrap();
        assert_eq!(again.id, task.id);
        assert_eq!(
            host.tasklists
                .agent_create(&space, 7, 1, "req-a", "Task A", "other", now)
                .unwrap_err(),
            "request_conflict"
        );
        assert_eq!(
            host.tasklists
                .agent_update(
                    &space,
                    7,
                    task.id,
                    2,
                    Change { status: Some(Status::Waiting), ..Default::default() },
                    WorkerView::default(),
                    now
                )
                .unwrap_err(),
            "stale_context"
        );
        let updated = host
            .tasklists
            .agent_update(
                &space,
                7,
                task.id,
                1,
                Change {
                    status: Some(Status::Waiting),
                    note: Some("Waiting for review".into()),
                    ..Default::default()
                },
                WorkerView::default(),
                now,
            )
            .unwrap();
        assert_eq!((updated.revision, updated.status), (2, Status::Waiting));
        let writes = host.take_task_writes();
        tasks::flush(writes);
        let same = host
            .tasklists
            .agent_update(
                &space,
                7,
                task.id,
                2,
                Change {
                    status: Some(Status::Waiting),
                    note: Some("Waiting for review".into()),
                    ..Default::default()
                },
                WorkerView::default(),
                now,
            )
            .unwrap();
        assert_eq!(same.revision, 2);
        assert!(host.take_task_writes().is_empty(), "an unchanged update writes nothing");
        let empty = host.tasklists.create(&space, "Empty note", "", now).unwrap();
        assert_eq!(
            host.tasklists
                .agent_update(
                    &space,
                    7,
                    empty.id,
                    1,
                    Change { status: Some(Status::NeedsYou), ..Default::default() },
                    WorkerView::default(),
                    now
                )
                .unwrap_err(),
            "invalid_params"
        );
        for i in 0..30 {
            host.tasklists
                .agent_create(&space, 9, 1, &format!("rate-{i}"), &format!("Rate {i}"), "", now)
                .unwrap();
        }
        assert_eq!(
            host.tasklists
                .agent_create(&space, 9, 1, "rate-30", "Rate 30", "", now)
                .unwrap_err(),
            "rate_limited"
        );
        let second = host.tasklists.create(&space, "Running", "", now).unwrap();
        host.tasklists
            .start_run(&space, Some(second.id), "run-x", "Running", false, now)
            .unwrap();
        let mut run = live(&space);
        run.title = "Running".into();
        run.coordinator = Some(2);
        host.live.insert("run-x".into(), run);
        let worker = host.tasklists.worker(&space, second.id, &host.live);
        assert!(worker.running && !worker.reported_done);
        let revision = host.tasklists.task(&space, second.id).unwrap().revision;
        assert_eq!(
            host.tasklists
                .agent_update(
                    &space,
                    7,
                    second.id,
                    revision,
                    Change { status: Some(Status::Planned), ..Default::default() },
                    worker,
                    now
                )
                .unwrap_err(),
            "worker_running"
        );
    }

    #[test]
    fn unbind_wakes_agent_tasks_and_clear_tasks_removes_closed_ones() {
        use super::super::task_list::{Change, Status};
        let (mut host, _scope, space, _path, _dir) = task_host();
        host.coordinators
            .insert(space.clone(), delegation::tests::coordinator(1, true, 2));
        let now = clock();
        let task = host
            .tasklists
            .agent_create(&space, 7, 1, "req-u", "Agent task", "", now)
            .unwrap();
        host.unbind(&space, true, true).unwrap();
        let ended = host.tasklists.task(&space, task.id).unwrap();
        assert_eq!((ended.status, ended.note.as_str()), (Status::Waiting, "Coordinator ended"));

        let open = host.tasklists.create(&space, "Open", "", now).unwrap();
        let closed = host.tasklists.create(&space, "Closed", "", now).unwrap();
        host.tasklists
            .update_person(
                &space,
                closed.id,
                1,
                Change { status: Some(Status::Canceled), ..Default::default() },
                now,
            )
            .unwrap();
        host.clear_tasks(&space, Permissions::none().allow(Permission::Assign))
            .unwrap();
        assert!(host.tasklists.task(&space, closed.id).is_none());
        assert!(host.tasklists.task(&space, open.id).is_some());
    }

    #[test]
    fn continuing_a_closed_task_reopens_it_only_for_a_person() {
        use super::super::task_list::{Change, Status};
        let (mut host, _scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host.tasklists.create(&space, "Closed", "", now).unwrap();
        host.tasklists
            .update_person(
                &space,
                task.id,
                1,
                Change { status: Some(Status::Canceled), ..Default::default() },
                now,
            )
            .unwrap();
        assert_eq!(
            host.tasklists
                .start_run(&space, Some(task.id), "run-a", "Closed", false, now)
                .unwrap_err(),
            "task_closed"
        );
        let id = host
            .tasklists
            .start_run(&space, Some(task.id), "run-b", "Closed", true, now)
            .unwrap();
        assert_eq!(id, task.id);
        let task = host.tasklists.task(&space, task.id).unwrap();
        assert_eq!(task.status, Status::InProgress);
        assert_eq!(task.runs, vec!["run-b".to_owned()]);
    }

    #[test]
    fn the_token_address_and_pane_never_enter_argv_the_digest_the_preview_or_a_log() {
        use super::super::worker_request::tests::named_settings;
        let dir = tempfile::tempdir().unwrap();
        let (settings, _, _) = named_settings(dir.path(), "codex", "--yolo");
        let member = Member {
            provider: "codex".into(),
            tab_name: "a".into(),
            brief: "do the work".into(),
            ..Default::default()
        };
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(7),
            cli: Some("/opt/tyller-cli"),
        };
        let made = review(
            &scope,
            &Team { mcp: true, ..Team::default() },
            &settings,
            &[member],
            &[None],
        )
        .unwrap();
        let launch = &made.launches[0];
        let log = super::allow::auto_start_line("s", "codex", None);
        for secret in ["tok-4d9c1f7e2a", "127.0.0.1:51827", "19041"] {
            for text in [
                launch.argv.join("\0"),
                launch.command.clone(),
                made.digest.clone(),
                log.clone(),
            ] {
                assert!(!text.contains(secret), "{secret} in {text}");
            }
        }
    }

    #[test]
    fn a_failed_report_counts_as_reported_for_agent_canceled() {
        use super::super::task_list::{Change, Status};
        let (mut host, _scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host.tasklists.create(&space, "Failed work", "", now).unwrap();
        host.tasklists
            .start_run(&space, Some(task.id), "run-fail", "Failed work", false, now)
            .unwrap();
        let mut run = live(&space);
        run.title = "Failed work".into();
        run.coordinator = Some(2);
        run.set_report_state("cannot go on", None, Some("failed"));
        host.live.insert("run-fail".into(), run);
        let worker = host.tasklists.worker(&space, task.id, &host.live);
        assert!(worker.running && worker.reported_done);
        let revision = host.tasklists.task(&space, task.id).unwrap().revision;
        let updated = host
            .tasklists
            .agent_update(
                &space,
                7,
                task.id,
                revision,
                Change { status: Some(Status::Canceled), ..Default::default() },
                worker,
                now,
            )
            .unwrap();
        assert_eq!(updated.status, Status::Canceled);
    }

    #[test]
    fn every_live_run_guards_agent_status_and_cancel_stops_all_not_taken_over() {
        use super::super::task_list::{Change, Status};
        let (mut host, scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host.tasklists.create(&space, "Two", "", now).unwrap();
        for (id, name, pty, taken) in
            [("run-1", "one", 3u32, false), ("run-2", "two", 4, false), ("run-3", "three", 5, true)]
        {
            host.tasklists
                .start_run(&space, Some(task.id), id, "Two", false, now)
                .unwrap();
            let mut run = live(&space);
            run.title = "Two".into();
            run.name = name.into();
            run.pty = pty;
            run.coordinator = Some(2);
            run.manual = taken;
            run.taken_over = taken;
            host.live.insert(id.into(), run);
        }
        host.live
            .get_mut("run-2")
            .unwrap()
            .set_report_state("done", None, Some("done"));
        let worker = host.tasklists.worker(&space, task.id, &host.live);
        assert!(worker.running && !worker.reported_done, "the older run has not reported");
        let revision = host.tasklists.task(&space, task.id).unwrap().revision;
        assert_eq!(
            host.tasklists
                .agent_update(
                    &space,
                    7,
                    task.id,
                    revision,
                    Change { status: Some(Status::Done), ..Default::default() },
                    worker,
                    now,
                )
                .unwrap_err(),
            "worker_running"
        );
        host.live
            .get_mut("run-1")
            .unwrap()
            .set_report_state("done", None, Some("done"));
        host.live
            .get_mut("run-3")
            .unwrap()
            .set_report_state("boom", None, Some("failed"));
        let worker = host.tasklists.worker(&space, task.id, &host.live);
        assert!(worker.running && worker.reported_done, "a failed report counts as reported");
        host.tasklists
            .agent_update(
                &space,
                7,
                task.id,
                revision,
                Change { status: Some(Status::Done), ..Default::default() },
                worker,
                now,
            )
            .unwrap();

        let second = host.tasklists.create(&space, "Stop both", "", now + 10).unwrap();
        for (id, pty, taken) in [("a", 11u32, false), ("b", 12, false), ("c", 13, true)] {
            host.tasklists
                .start_run(&space, Some(second.id), id, "Stop both", false, now + 10)
                .unwrap();
            let mut run = live(&space);
            run.title = "Stop both".into();
            run.pty = pty;
            run.coordinator = Some(2);
            run.manual = taken;
            run.taken_over = taken;
            host.live.insert(id.into(), run);
        }
        let revision = host.tasklists.task(&space, second.id).unwrap().revision;
        let view = HostView {
            scope: &scope,
            enabled: true,
            activation_epoch: 5,
            permissions: Permissions::none().allow(Permission::Assign).allow(Permission::Stop),
            now_ms: now + 10,
        };
        assert_eq!(
            host.set_task_status(&view, second.id, revision, Status::Canceled, false, now + 10, |_| Ok(()))
                .unwrap_err(),
            "worker_running"
        );
        let mut stopped = Vec::new();
        host.set_task_status(&view, second.id, revision, Status::Canceled, true, now + 10, |run| {
            stopped.push(run.pty);
            Ok(())
        })
        .unwrap();
        assert_eq!(stopped, vec![11, 12]);
        assert!(!host.live.contains_key("a") && !host.live.contains_key("b"));
        assert!(host.live.contains_key("c"), "a taken-over terminal stays open");
        assert_eq!(
            host.tasklists.task(&space, second.id).unwrap().status,
            Status::Canceled
        );
    }

    #[test]
    fn an_exit_does_not_write_a_reported_failure_twice() {
        use super::super::task_list::{WorkerEvent, Status};
        let (mut host, _scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host.tasklists.create(&space, "Fail", "", now).unwrap();
        host.tasklists
            .start_run(&space, Some(task.id), "run-1", "Fail", false, now)
            .unwrap();
        host.tasklists
            .run_event(
                &space,
                "run-1",
                "Fail",
                WorkerEvent::Failed { run: "run-1".into(), reason: Some("boom".into()) },
                true,
                now + 1,
            );
        let revision = host.tasklists.task(&space, task.id).unwrap().revision;
        host.tasklists
            .update_person(
                &space,
                task.id,
                revision,
                super::super::task_list::Change {
                    status: Some(Status::NeedsYou),
                    note: Some("Which key?".into()),
                    ..Default::default()
                },
                now + 2,
            )
            .unwrap();
        host.tasklists.run_exit(
            &space,
            "run-1",
            "Fail",
            Some("failed"),
            Some("boom"),
            None,
            None,
            false,
            true,
            now + 3,
        );
        let task = host.tasklists.task(&space, task.id).unwrap();
        assert_eq!(task.status, Status::NeedsYou);
        assert_eq!(task.note, "Which key?");
    }

    #[test]
    fn a_freebuff_that_ends_with_an_open_task_needs_the_person() {
        use super::super::task_list::{Status, WorkerEvent};
        let (mut host, _scope, space, _path, _dir) = task_host();
        let now = clock();
        let mut end = |run_id: &str, provider: &str, seen: bool, report: Option<&str>, state| {
            let task = host.tasklists.create(&space, run_id, "", now).unwrap();
            let mut run = live(&space);
            run.provider = provider.into();
            run.seen_freebuff = seen;
            host.tasklists
                .emit(&space, task.id, WorkerEvent::Started { run: run_id.into() }, true, now)
                .unwrap();
            if let Some(report) = report {
                run.set_report_state(report, None, Some("done"));
                host.tasklists
                    .emit(&space, task.id, WorkerEvent::ReportedDone { run: run_id.into() }, true, now)
                    .unwrap();
            }
            host.live.insert(run_id.into(), run);
            // The coordinator is live: only a Freebuff's end goes past it.
            continuation::leave_run_bare(
                &mut host.live,
                &mut host.tasks,
                &mut host.exited,
                &mut host.tasklists,
                run_id,
                state,
                true,
            );
            let task = host.tasklists.task(&space, task.id).unwrap();
            (task.status, task.note.clone())
        };
        let told = "Freebuff ended without a report. Check what it changed, or start it again.";
        assert_eq!(end("a", "freebuff", false, None, None), (Status::NeedsYou, told.into()));
        assert_eq!(end("b", "wrapper", true, None, None), (Status::NeedsYou, told.into()));
        assert_eq!(end("c", "codex", false, None, None), (Status::Waiting, "Result unknown".into()));
        assert_eq!(end("d", "freebuff", false, None, Some("stopped")).0, Status::Waiting);
        assert_eq!(
            end("e", "freebuff", false, Some("ok"), None),
            (Status::Waiting, "Reported, coordinator checks it".into()),
        );
    }

    #[test]
    fn an_approval_opened_before_a_person_canceled_is_stale() {
        use super::super::task_list::{Change, Status};
        let (mut host, _scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host.tasklists.create(&space, "Fix", "", now).unwrap();
        host.tasklists
            .update_person(
                &space,
                task.id,
                1,
                Change { status: Some(Status::Canceled), ..Default::default() },
                now,
            )
            .unwrap();
        assert_eq!(
            host.tasklists
                .check_start_task(&space, Some(task.id), true, Some(&[]))
                .unwrap_err(),
            "stale_context"
        );
        assert!(host
            .tasklists
            .check_start_task(&space, Some(task.id), true, Some(&[task.id]))
            .is_ok());
        assert_eq!(
            host.tasklists
                .check_start_task(&space, Some(task.id), false, Some(&[task.id]))
                .unwrap_err(),
            "task_closed"
        );
    }

    #[test]
    fn declining_writes_the_note_as_a_person_change() {
        use super::super::task_list::{SetBy, Status};
        let (mut host, _scope, space, _path, _dir) = task_host();
        let team = delegation::tests::role_less_team();
        let settings = super::super::worker_request::tests::settings("--safe");
        let task = host.tasklists.create(&space, "Fix", "", 10).unwrap();
        let args = json!({
            "name":"backend","provider":"claude","brief":"Fix","requestId":"decline-me","task":task.id
        });
        let proposed = host
            .coordinators
            .entry(space.clone())
            .or_insert_with(|| delegation::tests::coordinator(1, true, 2))
            .propose(&args, &team, &settings)
            .unwrap();
        let proposal_id = proposed["proposalId"].as_str().unwrap().to_owned();
        let allowed = Permissions::none().allow(Permission::Assign).allow(Permission::Approve);
        let declined = host
            .coordinators
            .get_mut(&space)
            .unwrap()
            .decline(&[proposal_id], &team, 20, allowed)
            .unwrap();
        assert_eq!(declined, vec![task.id]);
        host.tasklists.mark_declined(&space, &declined, 20);
        let task = host.tasklists.task(&space, task.id).unwrap();
        assert_eq!(task.status, Status::Planned);
        assert_eq!(task.note, "Declined");
        assert_eq!(task.set_by, SetBy::Person);
        assert_eq!(task.person_revision, 1);
    }

    #[test]
    fn a_task_stops_asking_once_its_proposal_is_gone_without_an_answer() {
        use super::super::task_list::{Change, SetBy, Status, WorkerView};
        let (mut host, _scope, space, path, _dir) = task_host();
        let team = delegation::tests::role_less_team();
        let settings = super::super::worker_request::tests::settings("--safe");
        let now = clock();
        let needs_you = |note: &str| Change {
            status: Some(Status::NeedsYou),
            note: Some(note.into()),
            ..Default::default()
        };
        let mut ids = Vec::new();
        for title in ["Proposed", "Question", "Person", "Declined"] {
            let task = host.tasklists.create(&space, title, "", now).unwrap();
            ids.push(task.id);
            if title != "Question" {
                let args = json!({"name":title,"provider":"claude","brief":"Fix","requestId":title,"task":task.id});
                host.coordinators
                    .entry(space.clone())
                    .or_insert_with(|| delegation::tests::coordinator(1, true, 2))
                    .propose(&args, &team, &settings)
                    .unwrap();
            }
            if title == "Person" {
                host.tasklists
                    .update_person(&space, task.id, task.revision, needs_you("Mine"), now)
                    .unwrap();
            } else {
                host.tasklists
                    .agent_update(&space, 7, task.id, task.revision, needs_you("Asks"), WorkerView::default(), now)
                    .unwrap();
            }
        }
        let shown = |host: &Workers, id: u32| {
            let task = host.tasklists.task(&space, id).unwrap();
            (task.status, task.note.clone(), task.set_by)
        };
        host.follow_proposals(&space, now);
        for id in &ids {
            assert_eq!(shown(&host, *id).0, Status::NeedsYou, "still open");
        }
        for (path, bytes) in host.take_task_writes() {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let expired = (Status::Waiting, "Approval request expired".to_owned(), SetBy::Tyller);
        let question = (Status::NeedsYou, "Asks".to_owned(), SetBy::Agent);
        let person = (Status::NeedsYou, "Mine".to_owned(), SetBy::Person);

        // A restart: no coordinator and no proposal, only the file.
        let mut restarted = Workers::default();
        restarted.ensure_tasklist(&space, path);
        restarted.follow_proposals(&space, now);
        assert_eq!(shown(&restarted, ids[0]), expired);
        assert_eq!(shown(&restarted, ids[1]), (Status::Waiting, "Asks".to_owned(), SetBy::Tyller));
        assert_eq!(shown(&restarted, ids[2]), person);

        // The same host: one declined, the others run out.
        host.tasklists.mark_declined(&space, &[ids[3]], now);
        let later = now + 25 * 60 * 60 * 1000;
        host.follow_proposals(&space, later);
        assert_eq!(shown(&host, ids[0]), expired);
        assert_eq!(shown(&host, ids[1]), question);
        assert_eq!(shown(&host, ids[2]), person);
        assert_eq!(shown(&host, ids[3]), (Status::NeedsYou, "Declined".to_owned(), SetBy::Person));
    }

    #[test]
    fn a_stale_task_update_carries_the_current_task() {
        use super::super::task_list::{Change, Status};
        let mut lists = tasks::TaskLists::default();
        let task = lists.create("space", "Fix", "", 10).unwrap();
        lists
            .update_person(
                "space",
                task.id,
                1,
                Change { status: Some(Status::Waiting), ..Default::default() },
                11,
            )
            .unwrap();
        let error = lists
            .agent_update_detail(
                "space",
                7,
                task.id,
                1,
                Change { status: Some(Status::Done), ..Default::default() },
                super::super::task_list::WorkerView::default(),
                12,
            )
            .unwrap_err();
        let text = delegation::task_update_error(error);
        let detail = text.strip_prefix("stale_context:").expect("code prefix");
        assert_eq!(
            serde_json::from_str::<Value>(detail).unwrap(),
            json!({"task": task.id, "revision": 2, "status": "waiting"})
        );
    }

    #[test]
    fn a_refused_spawn_removes_the_task_it_created() {
        let mut lists = tasks::TaskLists::default();
        let team = delegation::tests::role_less_team();
        let settings = super::super::worker_request::tests::settings("--safe");
        let mut c = delegation::tests::coordinator(1, true, 2);
        let space = "space";
        let bad = json!({
            "name":"backend","provider":"claude","role":"gone","brief":"Fix","requestId":"bad-spawn"
        });
        let (id, created) = delegation::resolve_proposal_task(
            &mut lists,
            &c,
            space,
            "agent_spawn",
            &bad,
            None,
            10,
        )
        .unwrap()
        .unwrap();
        assert!(created);
        let mut request = bad.clone();
        request["task"] = json!(id);
        assert_eq!(
            delegation::submit_agent_task(
                &mut c,
                &mut lists,
                space,
                &request,
                Some(id),
                &team,
                &settings,
                || None,
            )
            .unwrap_err(),
            "unknown_role"
        );
        assert!(lists.tasks(space).is_empty());

        let ok = json!({"name":"backend","provider":"claude","brief":"Fix","requestId":"limit-spawn"});
        let (id, _) = delegation::resolve_proposal_task(
            &mut lists,
            &c,
            space,
            "agent_spawn",
            &ok,
            None,
            11,
        )
        .unwrap()
        .unwrap();
        let mut request = ok.clone();
        request["task"] = json!(id);
        let (result, _) = delegation::submit_agent_task(
            &mut c,
            &mut lists,
            space,
            &request,
            Some(id),
            &team,
            &settings,
            || Some(json!({"status":"limit_reached"})),
        )
        .unwrap();
        assert_eq!(result["status"], "limit_reached");
        assert!(lists.tasks(space).is_empty());

        let (id, _) = delegation::resolve_proposal_task(
            &mut lists,
            &c,
            space,
            "agent_spawn",
            &ok,
            None,
            12,
        )
        .unwrap()
        .unwrap();
        let mut request = ok;
        request["task"] = json!(id);
        let (result, fresh) = delegation::submit_agent_task(
            &mut c,
            &mut lists,
            space,
            &request,
            Some(id),
            &team,
            &settings,
            || None,
        )
        .unwrap();
        assert_eq!(result["status"], "pending_review");
        assert!(fresh);
        assert!(lists.task(space, id).is_some(), "a proposed task stays");
    }

    #[test]
    fn a_failed_automatic_start_marks_the_proposed_task_failed() {
        use super::super::task_list::Status;
        let rig = AutoRig::new(Approval::Always);
        let task = rig
            .workers
            .lock()
            .unwrap()
            .tasklists
            .create(&rig.space, "Fix two", "", clock())
            .unwrap();
        rig.hold_slot("taken", 1);
        let args = json!({
            "name":"taken","provider":"claude","brief":"Fix two","requestId":"auto-task","task":task.id
        });
        let start = rig.admit(&args, false, false).expect("decides before Reserve");
        assert_eq!(start.member.task, Some(task.id));
        let result = auto_start_with(
            &rig.workers,
            &start,
            None,
            |start| rig.reserve_real(start),
            |_, _| panic!("Reserve must refuse a used tab name"),
        );
        assert!(matches!(result, AutoResult::Failed(_)));
        let host = rig.workers.lock().unwrap();
        let task = host.tasklists.task(&rig.space, task.id).unwrap();
        assert_eq!(task.status, Status::Waiting);
        assert_eq!(task.note, "Failed");
        assert_eq!(task.runs, vec![start.proposal_id.clone()]);
    }

    #[test]
    fn a_failed_write_marks_the_space_dirty_again() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let list_path = super::super::task_list::tasklist_path(&workspace, "space", "/root").unwrap();
        let tasks_path = super::super::team_store::tasks_path(&workspace, "space", "/root").unwrap();
        let mut host = Workers::default();
        host.tasks.ensure("space", tasks_path);
        host.ensure_tasklist("space", list_path.clone());
        host.tasklists.create("space", "One", "", 10).unwrap();
        let locked = std::sync::Mutex::new(host);
        std::fs::create_dir(&list_path).unwrap();
        tasks::flush_tasks(&locked);
        assert!(list_path.is_dir(), "the failed write changed nothing");
        std::fs::remove_dir(&list_path).unwrap();
        tasks::flush_tasks(&locked);
        let saved: Value = serde_json::from_slice(&std::fs::read(&list_path).unwrap()).unwrap();
        assert_eq!(saved["tasks"][0]["title"], json!("One"));
    }

    #[test]
    fn the_task_list_is_written_before_the_runs_file() {
        use super::super::task_list::tasklist_path;
        let (mut host, _scope, space, list_path, dir) = task_host();
        let tasks_path = super::super::team_store::tasks_path(
            &dir.path().join("workspace.json"),
            &space,
            "/root",
        )
        .unwrap();
        host.tasklists.create(&space, "One", "", 10).unwrap();
        host.tasks.touch(&space);
        let writes = host.take_task_writes();
        assert_eq!(writes.len(), 2);
        assert_eq!(writes[0].0, list_path);
        assert_eq!(writes[1].0, tasks_path);
        assert_eq!(
            list_path,
            tasklist_path(&dir.path().join("workspace.json"), &space, "/root").unwrap()
        );
    }

    #[test]
    fn two_flushes_never_let_an_older_state_land_last() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let list_path = super::super::task_list::tasklist_path(&workspace, "space", "/root").unwrap();
        let tasks_path = super::super::team_store::tasks_path(&workspace, "space", "/root").unwrap();
        let mut host = Workers::default();
        host.tasks.ensure("space", tasks_path);
        host.ensure_tasklist("space", list_path.clone());
        host.tasklists.create("space", "First", "", 10).unwrap();
        let locked = std::sync::Arc::new(std::sync::Mutex::new(host));
        let thread_lock = locked.clone();
        let handle = std::thread::spawn(move || {
            let guard = tasks::lock_flush();
            let writes = thread_lock.lock().unwrap().take_task_writes();
            std::thread::sleep(std::time::Duration::from_millis(150));
            tasks::flush(writes);
            drop(guard);
        });
        std::thread::sleep(std::time::Duration::from_millis(30));
        locked
            .lock()
            .unwrap()
            .tasklists
            .create("space", "Second", "", 20)
            .unwrap();
        tasks::flush_tasks(&locked);
        handle.join().unwrap();
        let saved: Value = serde_json::from_slice(&std::fs::read(&list_path).unwrap()).unwrap();
        let titles: Vec<&str> = saved["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| task["title"].as_str().unwrap())
            .collect();
        assert!(titles.contains(&"First") && titles.contains(&"Second"), "{titles:?}");
    }

    #[test]
    fn a_batch_accepts_the_sixtieth_open_task_and_refuses_beyond() {
        let mut lists = tasks::TaskLists::default();
        for i in 0..58 {
            lists.create("space", &format!("T{i}"), "", 10 + i).unwrap();
        }
        assert!(lists.check_queue_room("space", 2).is_ok(), "58 + 2 = 60");
        assert_eq!(lists.check_queue_room("space", 3).unwrap_err(), "queue_full");
    }

    #[test]
    fn an_unreadable_task_file_is_not_written_and_a_later_load_succeeds() {
        use super::super::task_list::Status;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let tasks_path = super::super::team_store::tasks_path(&workspace, "space", "/root").unwrap();
        let list_path = super::super::task_list::tasklist_path(&workspace, "space", "/root").unwrap();
        let scope = SpaceScope::new("boot", "space", "sess").unwrap();
        let mut host = Workers::default();
        host.tasks.ensure("space", tasks_path);
        std::fs::create_dir(&list_path).unwrap();
        host.ensure_tasklist("space", list_path.clone());
        let mut run = live("space");
        run.title = "Still visible".into();
        host.live.insert("run".into(), run);
        let snapshot = host.snapshot(&host_view(&scope));
        assert_eq!(snapshot["runs"].as_array().unwrap().len(), 1);
        assert!(snapshot["tasks"].as_array().unwrap().is_empty());
        host.tasks.touch("space");
        assert!(host.take_task_writes().is_empty(), "nothing is written on a read error");
        assert!(list_path.is_dir() && !dir.path().join("missing.bad").exists());

        std::fs::remove_dir(&list_path).unwrap();
        let mut list = super::super::task_list::TaskList::new();
        let kept = super::super::task_list::create(&mut list, "Kept", "", 10).unwrap();
        std::fs::write(&list_path, serde_json::to_vec(&list).unwrap()).unwrap();
        host.ensure_tasklist("space", list_path);
        let loaded = host.tasklists.task("space", kept.id).unwrap();
        assert_eq!(loaded.status, Status::Planned);
        assert!(
            !host.take_task_writes().is_empty(),
            "the old runs file is written once the load succeeds"
        );
    }

    #[test]
    fn after_restart_a_live_root_worker_does_not_keep_an_old_in_progress_task() {
        use super::super::task_list::{Status, WorkerEvent};
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let tasks_path = super::super::team_store::tasks_path(&workspace, "space", "/root").unwrap();
        let list_path = super::super::task_list::tasklist_path(&workspace, "space", "/root").unwrap();
        let mut saved = super::super::task_list::TaskList::new();
        let old = super::super::task_list::create(&mut saved, "Old work", "", 10).unwrap();
        super::super::task_list::worker_event(
            &mut saved,
            old.id,
            WorkerEvent::Started { run: "old-run".into() },
            true,
            11,
        )
        .unwrap();
        std::fs::write(&list_path, serde_json::to_vec(&saved).unwrap()).unwrap();

        let mut host = Workers::default();
        host.tasks.ensure("space", tasks_path);
        let mut live_run = live("space");
        live_run.title = "New work".into();
        live_run.started_at = 20;
        host.live.insert("new-run".into(), live_run);
        host.ensure_tasklist("space", list_path);
        let tasks = host.tasklists.tasks("space");
        let old = tasks.iter().find(|task| task.title == "Old work").unwrap();
        assert_eq!(old.status, Status::Waiting);
        assert_eq!(old.note, "Tyller restarted, result unknown");
        let fresh = tasks.iter().find(|task| task.title == "New work").unwrap();
        assert_eq!(fresh.status, Status::InProgress);
    }

    #[test]
    fn coordinator_ended_only_waits_for_in_progress_tasks_without_a_live_run() {
        use super::super::task_list::Status;
        let (mut host, _scope, space, _path, _dir) = task_host();
        let now = clock();
        let task = host.tasklists.create(&space, "Doing", "", now).unwrap();
        host.tasklists
            .start_run(&space, Some(task.id), "run-1", "Doing", false, now)
            .unwrap();
        host.live.insert("run-1".into(), live(&space));
        assert_eq!(host.coordinator_ended(&space, now + 1), 0);
        assert_eq!(
            host.tasklists.task(&space, task.id).unwrap().status,
            Status::InProgress
        );
        host.live.remove("run-1");
        assert_eq!(host.coordinator_ended(&space, now + 2), 1);
        let task = host.tasklists.task(&space, task.id).unwrap();
        assert_eq!(task.status, Status::Waiting);
        assert_eq!(task.note, "Coordinator ended");
    }
}
