//! Checks the owner's request to replace a worker, before anything stops.

use super::*;

const NOT_ALLOWED: &str = "switch_not_allowed: Nothing was stopped. The owner approves every worker of this Space, so Tyller may not end one and start another by itself. Tell the owner to stop the old worker on its card, or to turn on Always allow, and then ask again";
const NO_WORKER: &str = "switch_no_worker: Nothing was done, because no worker of this task runs. Send agent_spawn with newWorker true and without switch";
const NOT_YOURS: &str = "switch_not_yours: Nothing was stopped. A person uses this worker, or another worker leads it, so only they can end it. Tell the owner";
const RUNNING: &str = "switch_running: Nothing was done. Tyller already replaces the worker of this task and tells you how it ends. Start no other worker for it";
const LINGERS: &str = "worker_still_running: Nothing was started. The old worker was stopped but its process still runs, so a second one could write beside it. Tell the owner to end that process first";
const TOO_LONG: &str = "prompt_too_large: Nothing was stopped. Tyller adds what the new worker must know about the old one. Send a brief that is 600 characters shorter";

/// What a request is checked against.
pub(in super::super::super) struct Asking<'a> {
    pub(in super::super::super) meta: &'a SpaceMeta,
    pub(in super::super::super) root: &'a str,
    pub(in super::super::super) team: &'a Team,
    pub(in super::super::super) settings: &'a Settings,
    pub(in super::super::super) model: &'a Workspace,
    pub(in super::super::super) registry: Option<&'a workspace::WorkspaceRegistry>,
    pub(in super::super::super) cli: Option<&'a str>,
}

impl Workers {
    /// The board of the chat that asks, also right after its Space was turned on.
    pub(in super::super::super) fn own_board(&mut self, owner: &Owner) -> Option<&mut Board> {
        let Owner::Bot(key, activation) = owner else {
            return None;
        };
        let new = || Board::new(owner.clone(), *activation as u32);
        let board = self.bots.entry(key.id.clone()).or_insert_with(new);
        if board.owner != *owner {
            *board = new();
        }
        Some(board)
    }

    /// Answers a call that asks for a switch, or that one under way forbids.
    pub(in super::super) fn switch_call(
        &mut self,
        (s, app, meta): (&Session, &AppHandle, &SpaceMeta),
        (owner, team): (&Owner, &Team),
        op: &str,
        args: &Value,
    ) -> Result<Option<Value>, String> {
        self.switch_allows(&meta.id, op, args)?;
        if args.get("switch").is_none() {
            return Ok(None);
        }
        let cli = app.try_state::<crate::modules::control::ControlState>();
        let cli = cli.and_then(|state| state.cli_path());
        let registry = app.state::<workspace::WorkspaceRegistry>();
        let at = Asking {
            meta,
            root: meta.root.as_deref().ok_or("no_context")?,
            team,
            settings: &agent_settings(app),
            model: &s.model,
            registry: Some(&registry),
            cli: cli.as_deref(),
        };
        self.ask_switch(&at, owner, args, clock()).map(Some)
    }

    /// Nothing else may start on a task while its worker is replaced.
    pub(in super::super::super) fn switch_allows(
        &self,
        space: &str,
        op: &str,
        args: &Value,
    ) -> Result<(), String> {
        let task = args["task"].as_u64().and_then(|n| u32::try_from(n).ok());
        let starts = matches!(op, "agent_spawn" | "agent_assign") && args.get("switch").is_none();
        let Some(task) = task.filter(|_| starts) else {
            return Ok(());
        };
        let own = |s: &Switch| s.starting && args["requestId"] == s.request();
        match self.tasks.switches.active(space, task) {
            Some(switch) if !own(switch) => Err(RUNNING.into()),
            _ if self.tasks.switches.blocks(space, task) => Err(LINGERS.into()),
            _ => Ok(()),
        }
    }

    /// Saves the owner's request to replace a worker. Nothing stops here, and
    /// nothing is saved when the replacement could not start.
    pub(in super::super::super) fn ask_switch(
        &mut self,
        at: &Asking<'_>,
        owner: &Owner,
        args: &Value,
        now: u64,
    ) -> Result<Value, String> {
        let Owner::Bot(_, activation) = owner else {
            return Err("permission_denied".into());
        };
        let space = at.meta.id.as_str();
        let id = args["requestId"].as_str().ok_or("invalid_params")?;
        let digest = fingerprint(args)?;
        let list = self.tasks.switches.list(space);
        if let Some(known) = list.iter().find(|s| s.id == id) {
            if known.digest != digest {
                return Err("request_conflict".into());
            }
            return Ok(receipt(known));
        }
        let task = args["task"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("invalid_params")?;
        self.tasklists.recall(space, task)?;
        let stored = self.tasklists.task(space, task).ok_or("not_found")?;
        if stored.status.is_closed() {
            return Err("task_closed: Nothing was stopped. Open the task again first".into());
        }
        if at.team.approval_mode() != Approval::Always {
            return Err(NOT_ALLOWED.into());
        }
        let before = self.tasks.switches.active(space, task).cloned();
        if before.as_ref().is_some_and(|s| s.phase != Phase::Waiting) {
            return Err(RUNNING.into());
        }
        if self.tasks.switches.blocks(space, task) {
            return Err(LINGERS.into());
        }
        let run_id = self.live_worker(space, task).ok_or(NO_WORKER)?;
        let run = &self.live[&run_id];
        let led = parts::leader(&self.live, self.tasklists.tasks(space), &run_id).is_some();
        if led
            || run.taken_over
            || !allow::auto_stop(at.team.approval_mode(), run, owner, space, *activation)
        {
            return Err(NOT_YOURS.into());
        }
        let name = args["name"].as_str().ok_or("invalid_params")?;
        let same = |(id, r): (&String, &Live)| *id != run_id && r.space == space && r.name == name;
        if self.live.iter().any(same) {
            return Err("conflict: Nothing was stopped. Another open worker has this name".into());
        }
        let pane = terminal_leaf(at.model, run.tab, run.pane)
            .and_then(|(terminal, _)| drive::pane_of(&terminal.tree, run.pane));
        let old = Old {
            run: run_id.clone(),
            name: run.name.clone(),
            pids: vec![run.talk.pid()],
            pane,
            report: run.report.clone(),
            stopped: false,
            interrupted: false,
        };
        // In the old folder, where its changes are.
        let shared = run
            .talk
            .checkout
            .as_ref()
            .is_some_and(|c| c.branch.is_none());
        let args = self.checked_start(at, owner, (args, stored), (&old, shared))?;
        let switch = Switch {
            id: id.to_owned(),
            digest,
            task,
            activation: *activation,
            now: args.1,
            args: args.0,
            old,
            phase: Phase::Waiting,
            since: now,
            told: false,
            starts: 0,
            starting: false,
            again: 0,
            new_run: None,
            error: None,
        };
        let reply = receipt(&switch);
        self.tasks.switches.edit(space, |list| {
            // The newest word of the owner counts. Nothing was done for the other.
            for old in list.iter_mut().filter(|s| s.task == task && s.active()) {
                old.enter(Phase::Failed, now);
                old.error = Some("replaced_by_newer_request".into());
            }
            list.push(switch);
        })?;
        Ok(reply)
    }

    /// The start as it will be sent, after the same checks as a real one. Also says
    /// whether the owner wants it without a safe point.
    fn checked_start(
        &self,
        at: &Asking<'_>,
        owner: &Owner,
        (args, task): (&Value, &task_list::Task),
        (old, shared): (&Old, bool),
    ) -> Result<(Value, bool), String> {
        let mut board = Board::new(owner.clone(), 0);
        by_hand::criteria_saved(&board, args, Some(task))?;
        by_hand::check_brief(args, task.done_means.as_deref())?;
        let space = at.meta.id.as_str();
        let name = args["name"].as_str().unwrap_or_default();
        flow::may_start(
            owner,
            &self.tasklists,
            (space, task.id),
            name,
            args,
            at.team,
        )?;
        let mut start = args.clone();
        let fields = start.as_object_mut().ok_or("invalid_params")?;
        let now = fields.remove("switch").is_some_and(|when| when == "now");
        // The task keeps them, and an edit until the start must not be undone.
        fields.remove("doneMeans");
        fields.insert("newWorker".into(), json!(true));
        if shared && !fields.contains_key("placement") && !fields.contains_key("target") {
            fields.insert("placement".into(), json!("shared"));
        }
        let mut request = start.clone();
        let brief = args["brief"].as_str().unwrap_or_default();
        let whole = take_over(old, brief);
        if whole == brief {
            return Err(TOO_LONG.into());
        }
        request["brief"] = json!(whole);
        by_hand::add_done_means(&mut request, task.done_means.as_deref());
        let refused = |error: String| {
            let code = failed_code(&error);
            let why = failed_reason(&code);
            format!("switch_refused: Nothing was stopped, because the new worker could not start ({code}). {why}")
        };
        let proposed = board
            .propose(&request, at.team, at.settings)
            // What it wrote for the agent stays as it is.
            .map_err(|error| {
                if error.contains(':') {
                    error
                } else {
                    refused(error)
                }
            })?;
        let id = proposed["proposalId"].as_str().ok_or("invalid_params")?;
        let member = board.proposals.get(id).and_then(|p| p.member.clone());
        let mut member = member.ok_or("invalid_params")?;
        settle_folder(&mut member, at.root);
        let scope = ReviewScope {
            space: &at.meta.name,
            root: at.root,
            session: "",
            epoch: 0,
            coordinator: Some(owner.clone()),
            cli: at.cli,
        };
        let members = std::slice::from_ref(&member);
        review(&scope, at.team, at.settings, members, &[None])
            .and_then(|_| {
                let lists = &self.tasklists;
                placement::review(at.registry, at.root, space, "", members, lists)
            })
            .map_err(refused)?;
        Ok((start, now))
    }
}

fn receipt(switch: &Switch) -> Value {
    let status = match switch.phase {
        Phase::Done => "starting",
        Phase::Failed => "failed",
        _ => "switching",
    };
    let mut reply = json!({
        "status":status, "task":switch.task, "switchId":switch.id, "phase":switch.phase,
        "replaces":switch.old.name,
    });
    match switch.phase {
        Phase::Done => reply["runId"] = json!(switch.new_run),
        Phase::Failed => reply["reason"] = json!(switch.error),
        _ => reply["advice"] = json!("Tyller ends the old worker at a safe point and then starts this one. Nobody has to press Stop. Tell the owner in one sentence that the switch is under way, not that it is done, and end the turn. An event tells you how it ended or that nothing proves a safe point."),
    }
    reply
}
