//! One service for native workspace windows and scoped browser documents.
use super::coordinator_bot::Owner;
use super::worker_request::{fingerprint, review, Action, Member, Request, Review, ReviewScope};
use super::worker_roles::{Approval, Team};
use super::*;
use crate::modules::pty::worker::TypeBrief;
use crate::modules::{agent_tasks::*, web_remote::WebRemoteState};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Component;

mod activity;
mod bot;
pub(super) use activity::{comment_ended, comment_task, task_activity};
#[cfg(unix)]
pub(super) use bot::refresh_proposal;
pub(super) use bot::{answer_task, ask_lost, bot_read, track_request, Prepare};
pub(super) mod next_move;
#[cfg(unix)]
use delegation::switching::drive as drive_switches;
#[cfg(unix)]
pub(super) use delegation::switching::resume as resume_switches;
#[cfg(unix)]
pub(super) use delegation::{bot_write, check_asked_model, finish_call, flow::after_part};
#[cfg(unix)]
pub(super) use tasks::page;
mod actions;
mod approve;
mod auto_start;
#[cfg(unix)]
pub(crate) use super::task_list::flow::CODES as FLOW_CODES;
#[cfg(any(unix, test))]
pub(crate) use auto_start::failed_code;
mod board;
mod caller;
mod changes;
pub(crate) mod cleanup;
pub(super) mod evidence;
mod execute;
mod files;
mod links;
mod live;
pub(crate) mod notices;
mod questions;
mod reach;
mod reserve;
pub(crate) mod retention;
mod snapshot;
mod start_facts;
mod typing;

use actions::*;
use approve::*;
use auto_start::*;
pub(crate) use caller::*;
use execute::*;
use files::*;
use live::*;
pub(crate) use reach::*;
use reserve::*;
use typing::*;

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
    placements: Vec<placement::ReviewPlacement>,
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
#[cfg(target_os = "linux")]
pub(super) fn direct_decision_changed(app: &AppHandle, space: &str) {
    panel_topic::sync(app, Some(space));
}
/// The board shows what the Coordinator chat of a Space does.
pub(super) fn coordinator_changed(app: &AppHandle) {
    panel_topic::sync(app, None);
}
mod placement;
mod restart;
mod tasks;
pub(crate) use continuation::session_seen;
pub(crate) use delegation::public_agent;
pub(super) use restart::recover_terminals;
pub(crate) use restart::worker_pane;
struct Live {
    retry_of: Option<String>,
    inbox: mailbox::Mailbox,
    provider: String,
    model: Option<String>,
    title: String,
    started_at: u64,
    updated_at: u64,
    output: OutputActivity,
    owner_session: String,
    coordinator: Option<Owner>,
    role: Option<String>,
    report: Option<String>,
    /// "question", "failed" or "done"; a progress report clears it.
    report_state: Option<String>,
    /// The result file of the latest report, only ever passed on as a path.
    artifact: Option<mailbox::ResultRef>,
    /// What it was given, so it can read it again.
    brief: String,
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
    wait: Option<snapshot::RunWait>,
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
}
/// Deletes what the data folder keeps for one Space: team, runs, tasks, usage.
pub(super) fn remove_space_files(workspace: &std::path::Path, space: &str, root: &str) {
    let _order = tasks::lock_flush();
    if let Ok(list) = super::task_list::tasklist_path(workspace, space, root) {
        if let Err(e) = super::task_list::remove_archive(&list) {
            log::warn!("could not remove the closed tasks of a deleted Space: {e}");
        }
    }
    for path in [
        super::team_store::path(workspace, space, root),
        super::team_store::path(workspace, space, root)
            .map(|path| super::team_store::plan_first_path(&path)),
        super::team_store::tasks_path(workspace, space, root),
        super::team_store::tasks_path(workspace, space, root).map(|path| tasks::tabs_path(&path)),
        super::team_store::tasks_path(workspace, space, root)
            .map(|path| tasks::switches_path(&path)),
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
    bots: HashMap<String, delegation::Board>,
    coordinators: HashMap<String, delegation::Coordinator>,
    /// request key -> (payload fingerprint, tabId) for idempotent starts.
    coordinator_starts: Starts,
    tickets: HashMap<String, Ticket>,
    live: HashMap<String, Live>,
    /// Oldest first; only for follow-ups to a worker that has exited.
    exited: Vec<continuation::Past>,
    /// Left since the last save. A later review can go on with them.
    left: Vec<continuation::Past>,
    panels: HashMap<String, panel_topic::Panel>,
    /// When the panel topic wakes up to drop an expired decision.
    wake: Option<u64>,
    watching: bool,
    /// When the workers that split a task are looked at again.
    leaders_at: Option<u64>,
    /// Admitted when the owner chose to allow everything, until they have a place.
    held: Vec<delegation::PendingStart>,
    allow_seq: u64,
    auto_seq: u64,
    /// Last contact by pty, copied from the control server.
    contacts: HashMap<u32, u64>,
    /// Finished runs that stopped within 10 s without contact.
    finished_reach: HashMap<String, &'static str>,
}

/// The exit of a worker's terminal closes no tab in a window: the host closes
/// it, or it stays and says what happened.
pub(crate) fn keeps_exited_tab(app: &AppHandle, model: &Workspace, pane: u32) -> bool {
    app.try_state::<Mutex<Workers>>().is_some_and(|state| {
        state
            .lock()
            .is_ok_and(|host| host.keeps_exited(model, pane))
    })
}

/// The word a caller and the panel get for how a run starts.
fn conversation(continues: bool) -> &'static str {
    if continues {
        "continues"
    } else {
        "new"
    }
}

fn failure(e: RegistryError) -> String {
    e.code().into()
}
fn agent_settings(app: &AppHandle) -> tyller_state::settings::Settings {
    app.state::<SettingsStore>().read_settings(Clone::clone)
}
fn clock() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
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
        let set = matches!(
            req.action,
            Action::SetApproval { .. } | Action::SaveSettings { .. }
        );
        if set && result.is_ok() {
            // A start can wait for the end of an old process; the answer does not.
            tauri::async_runtime::spawn_blocking(move || start_waiting(&app, &req.space_id));
        }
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
    let mut reply = execute_inner(app, caller, req, None)?;
    tasks::tell_unsaved(
        app.state::<Mutex<Workers>>().inner(),
        &req.space_id,
        &mut reply,
    );
    Ok(reply)
}

/// What one admission has checked under the workspace lock, for the actions that
/// are long enough to be their own function.
struct Admission<'a> {
    app: &'a AppHandle,
    caller: &'a Caller,
    req: &'a Request,
    meta: &'a SpaceMeta,
    root: &'a str,
    session: String,
    permissions: Permissions,
    manage: bool,
    view: HostView<'a>,
    team_path: PathBuf,
    cli: Option<&'a str>,
}

#[cfg(test)]
pub(super) mod tests;
