//! Starting a proposal without a click.

use super::*;

pub(super) fn check_placements(
    current: Vec<placement::ReviewPlacement>,
    prior: &[placement::ReviewPlacement],
    auto: Option<&delegation::PendingStart>,
) -> Result<(), String> {
    if current.len() != prior.len()
        || !current.into_iter().zip(prior).all(|(now, then)| {
            (!auto.is_some_and(|s| s.clean_only) || now.clean_worktree())
                && now.matches_review(then)
        })
    {
        return Err("stale_context".into());
    }
    Ok(())
}

/// The result of one automatic start, so the agent call can answer without
/// leaking raw errors.
pub(super) enum AutoResult {
    Started,
    LimitReached(Value),
    Failed(String),
    Asked,
}

pub(super) const START_FAILED: &str = "start_failed";

impl AutoResult {
    pub(super) fn failed_reply(reason: &str, task: Option<u32>) -> Value {
        let mut reply = json!({"status":"failed","reason":START_FAILED,"advice":reason});
        if let Some(task) = task {
            reply["task"] = json!(task);
            reply["advice"] = json!(format!(
                "{reason} Task #{task} is still open: assign it again once this is solved, and create no other task for it."
            ));
        }
        reply
    }
}

/// Never log paths or commands from a failed start.
pub(crate) fn failed_code(error: &str) -> String {
    use crate::modules::git::task_worktree::placement::INSIDE;
    let word = |text: &str| {
        text.len() <= 40
            && text.starts_with(|c: char| c.is_ascii_lowercase())
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    if word(error) {
        return error.to_owned();
    }
    // "code: detail" of the host. A program name has no underscore here.
    let head = error.split(':').next().unwrap_or_default();
    if word(head) && head.contains('_') {
        return head.to_owned();
    }
    if let Some((_, rest)) = error.split_once("os error ") {
        let number: String = rest.chars().take_while(char::is_ascii_digit).collect();
        return format!("os_error_{number}");
    }
    match error {
        "CLI unavailable" => "cli_unavailable",
        INSIDE => "inside_git_repository",
        "not granted" => "not_granted",
        "permission denied" => "permission_denied",
        "workspace root is no longer authorized" => "root_not_authorized",
        e if e.starts_with("path is outside the authorized workspace") => "root_not_authorized",
        e if e.starts_with("Unable to spawn") => "spawn_failed",
        _ => "other",
    }
    .to_owned()
}

/// Why it failed, in plain words.
pub(super) fn failed_reason(code: &str) -> &'static str {
    match code {
        "cli_unavailable" | "spawn_failed" => "This agent is not installed, or its program is not on PATH.",
        "shared_required" => {
            "This Space is not a Git repository, so a worker cannot get a worktree or a target branch here. Start it again with placement shared."
        }
        "worker_still_running" => {
            "Another worker of this task is still open and has not reported done. Wait for its report, then start this one."
        }
        "unknown_agent" => "This agent is turned off in Settings.",
        "unsupported_command" => {
            "The start command of this agent needs a shell. Change it in Settings."
        }
        "inside_git_repository" => {
            "This Space is a folder inside a Git repository. Start it again with placement shared, or open the main folder of the repository as the Space."
        }
        "detached_head" => {
            "The repository has no branch checked out. Start it again with a target branch."
        }
        "conflict" => {
            "Another open worker already has this name. Give it the task once it is free, or start one with another name."
        }
        "stale_context" => "Something changed while the worker was starting. Start it again.",
        "not_granted" => {
            "The turn of the Coordinator ended or lost its permission before the worker started. Start it again."
        }
        "permission_denied" | "root_not_authorized" => {
            "Tyller may not start a worker in the folder of this Space. Open the folder again."
        }
        "prompt_too_large" => "The prompt is too long. Start it again with a shorter one.",
        "task_closed" => "A person closed this task. Reopen it first.",
        _ => "The worker could not start.",
    }
}

/// Runs the automatic start outside the locks: Reserve then Approve, with the
/// compensation the start needs when either refuses. The calls are passed in
/// so tests can run the real decision path without the app.
pub(super) fn auto_start_with(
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
            if let Some(c) = host.start_board(start) {
                c.remember_started(&start.proposal_id, &start.digest);
            }
        }
        allow::log_auto_start(&start.space_id, &start.member.provider, start.allow_id);
        return AutoResult::Started;
    }
    let error = outcome.err().unwrap_or_default();
    let always = start.allow_id.is_none() && !start.clean_only;
    let code = failed_code(&error);
    if code != "limit_reached" {
        log::warn!(
            "workers: automatic start failed provider={} code={code}",
            start.member.provider
        );
    }
    let retry = code == "candidate_required";
    let result = if retry {
        AutoResult::Failed(error)
    } else if always && error == "limit_reached" {
        let advice = match workers.lock() {
            Ok(host) => allow::finished_own(
                &host.live,
                &start.owner,
                &start.space_id,
                start.activation_epoch,
            ),
            Err(_) => false,
        };
        let mut limit = allow::worker_limit(&start.owner, advice, cli);
        if start.by.is_some() {
            limit["advice"] = json!(delegation::parts::LIMIT);
        }
        AutoResult::LimitReached(limit)
    } else if always {
        AutoResult::Failed(failed_reason(&code).to_owned())
    } else {
        AutoResult::Asked
    };
    if let Ok(mut host) = workers.lock() {
        // Release the reservation.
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
        if always && !retry {
            // Paste-wait and a busy-worker refusal record no failed run.
            let waits = start.member.task.is_some_and(|task| {
                code == "worker_still_running"
                    || host.waits_for_paste(&start.space_id, task).is_some()
            });
            if let (AutoResult::Failed(reason), false) = (&result, waits) {
                let now = clock();
                let run_id = run_id.unwrap_or_else(|| start.proposal_id.clone());
                let task = tasks::Task {
                    pane: None,
                    retry_of: None,
                    checkout: None,
                    task_id: run_id.clone(),
                    title: start
                        .member
                        .title
                        .clone()
                        .unwrap_or_else(|| start.member.tab_name.clone()),
                    tab_name: start.member.tab_name.clone(),
                    provider: start.member.provider.clone(),
                    model: start.member.model.clone(),
                    account: None,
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
                    let coordinator_live = host.start_board(start).is_some();
                    let _ = host.tasklists.link_failed(
                        &start.space_id,
                        task_id,
                        &run_id,
                        (reason, code == "conflict"),
                        coordinator_live,
                        now,
                    );
                }
            }
            // One that waited goes back in the queue, see `start_held`.
            let waits = start.waited && matches!(result, AutoResult::LimitReached(_));
            if let Some(c) = host.start_board(start).filter(|_| !waits) {
                c.forget_start(&start.proposal_id);
            }
        } else {
            let same = host.start_board(start).is_some();
            let board = match start.owner {
                Owner::Terminal(_) => host
                    .coordinators
                    .get_mut(&start.space_id)
                    .map(|c| &mut c.board),
                Owner::Bot(..) => host.bots.get_mut(&start.space_id),
            };
            if let Some(c) = board {
                if c.owner == start.owner {
                    if let Some(allow) = c.allow.as_mut().filter(|a| Some(a.id) == start.allow_id) {
                        if start.clean_only || retry {
                            // A warning must not drop the narrower session limits.
                            allow.used = allow.used.saturating_sub(1);
                            allow.active = allow.active.saturating_sub(1);
                        } else {
                            allow::log_allow_end(&start.space_id, allow.id, "start_failed");
                            c.allow = None;
                        }
                    }
                }
                if same && retry {
                    c.forget_start(&start.proposal_id);
                } else if same {
                    if let Some(p) = c.proposals.get_mut(&start.proposal_id) {
                        let why = match start.clean_only {
                            true => delegation::Asks::NotClean,
                            false => delegation::Asks::StartFailed,
                        };
                        p.why = Some(why);
                        why.log(&start.space_id, &start.member.provider, "start");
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
pub(super) fn auto_start(app: &AppHandle, start: &delegation::PendingStart) -> AutoResult {
    let state = app.state::<Mutex<Workers>>();
    let cli = app
        .try_state::<crate::modules::control::ControlState>()
        .and_then(|state| state.cli_path());
    auto_start_with(
        state.inner(),
        start,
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

/// Who asked for this start still may: the worker that splits its task, or the
/// turn of the chat's Coordinator.
pub(super) fn may_begin(
    app: &AppHandle,
    s: &Session,
    start: &delegation::PendingStart,
    meta: &SpaceMeta,
) -> Result<(), String> {
    if let Some(run) = &start.by {
        let state = app.state::<Mutex<Workers>>();
        let host = state.lock().map_err(|_| "worker registry unavailable")?;
        return host.may_start_part(start, run, &s.path, meta);
    }
    if start.outlives_turn() {
        let root = meta.root.as_deref().unwrap_or_default();
        let team = team_store::load(&team_store::path(&s.path, &meta.id, root)?)?;
        return match starts_all(&start.owner, team).approval_mode() {
            Approval::Always => Ok(()),
            Approval::Ask => Err("stale_context".into()),
        };
    }
    if matches!(start.owner, Owner::Bot(..)) {
        let permit = start.permit.as_ref().ok_or("stale_context")?;
        permit.check(app, s, &start.owner, start.team_revision)?;
    }
    Ok(())
}

/// With Full access the chat's workers start by themselves. The stored choice
/// stays for Limited.
pub(super) fn starts_all(owner: &Owner, mut team: Team) -> Team {
    if matches!(owner, Owner::Bot(..)) && team.full_access() {
        team.approval = Some(Approval::Always);
    }
    team
}

/// Starts what still waits on a card once the owner has chosen to allow
/// everything. Their Coordinator asked before, so no turn of it is needed.
pub(super) fn start_waiting(app: &AppHandle, space: &str) {
    let held = app.state::<WorkspaceService>().with_session(|s| {
        let (meta, root) = super::usage::local_root(&s.model, space)?;
        let pref = meta.orchestration.filter(|p| p.enabled);
        let epoch = u64::from(pref.ok_or("orchestration_disabled")?.activation_epoch);
        let team = team_store::load(&team_store::path(&s.path, space, &root)?)?;
        let state = app.state::<Mutex<Workers>>();
        let mut host = state.lock().map_err(|_| "unavailable")?;
        let at = (meta, root.as_str(), s.stamp.boot_id.as_str(), epoch);
        host.hold_waiting(&team, &agent_settings(app), at);
        Ok(())
    });
    match held {
        Ok(()) => start_held(app),
        Err(error) => log::warn!("workers: open cards were kept code={}", failed_code(&error)),
    }
}

/// Starts them one after another, so that each counts in the limit of the next.
pub(super) fn start_held(app: &AppHandle) {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let next = || app.state::<Mutex<Workers>>().lock().ok()?.next_held();
    while let Some(start) = next() {
        let space = start.space_id.clone();
        if let AutoResult::LimitReached(_) = auto_start(app, &start) {
            if let Ok(mut host) = app.state::<Mutex<Workers>>().lock() {
                host.hold_again(start);
            }
            return;
        }
        panel_topic::sync(app, Some(&space));
    }
}

impl Workers {
    /// Takes the open cards of a Space whose owner allows everything.
    pub(super) fn hold_waiting(
        &mut self,
        team: &Team,
        settings: &tyller_state::settings::Settings,
        (meta, root, boot_id, epoch): (&SpaceMeta, &str, &str, u64),
    ) {
        let space = meta.id.as_str();
        // The same choice after another save.
        for start in self.held.iter_mut().filter(|s| s.space_id == space) {
            start.team_revision = team.revision;
        }
        let bot = self.bots.get_mut(space);
        let bot = bot.filter(|b| team.mcp && b.current(space, root, epoch));
        let terminal = self.coordinators.get_mut(space).filter(|c| c.live);
        for board in bot.into_iter().chain(terminal.map(|c| &mut c.board)) {
            let team = starts_all(&board.owner, team.clone());
            if team.approval_mode() != Approval::Always {
                // The owner wants to be asked again, also for what still waits.
                let theirs =
                    |s: &delegation::PendingStart| s.space_id == space && s.owner == board.owner;
                let held = std::mem::take(&mut self.held);
                let (back, kept): (Vec<_>, _) = held.into_iter().partition(theirs);
                self.held = kept;
                for start in back {
                    if let Some(p) = board.proposals.get_mut(&start.proposal_id) {
                        delegation::Asks::AskFirst.log(space, &start.member.provider, "waiting");
                        p.why = Some(delegation::Asks::AskFirst);
                        p.member = Some(start.member);
                    }
                }
                continue;
            }
            let open = board.proposals.iter().filter(|(_, p)| p.member.is_some());
            let mut ids: Vec<_> = open.map(|(id, p)| (p.until, id.clone())).collect();
            ids.sort();
            for (_, id) in ids {
                let ctx = delegation::AdmitCtx {
                    op: "waiting",
                    meta,
                    team: &team,
                    settings,
                    root,
                    space_id: space,
                    boot_id,
                    epoch,
                    followup_ends_live: false,
                    verify: &|_, _| Err("stale_context".into()),
                    seq: &mut self.auto_seq,
                };
                let start = delegation::admit_auto(board, &id, ctx, clock());
                let waited = |s| delegation::PendingStart { waited: true, ..s };
                self.held.extend(start.map(waited));
            }
        }
    }

    /// The first held start that has a place: a free one, or that of its worker.
    fn held_ready(&self) -> Option<usize> {
        self.held.iter().position(|s| {
            let origin = s.member.origin.as_ref();
            origin.is_some_and(|run| self.live.contains_key(run))
                || !allow::at_capacity(&self.live, &s.space_id, s.activation_epoch)
        })
    }

    /// Another worker took the place first, so it waits for the next one.
    pub(super) fn hold_again(&mut self, mut start: delegation::PendingStart) {
        self.auto_seq = self.auto_seq.saturating_add(1);
        start.request_id = format!("auto-{}", self.auto_seq);
        self.held.insert(0, start);
    }

    pub(super) fn has_held(&self) -> bool {
        self.held_ready().is_some()
    }

    pub(super) fn next_held(&mut self) -> Option<delegation::PendingStart> {
        self.held_ready().map(|at| self.held.remove(at))
    }
}
