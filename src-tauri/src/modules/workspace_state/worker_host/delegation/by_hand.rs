//! A worker whose prompt a person pastes: its agent is set to that, or the
//! automatic start did not get the prompt in.

use super::*;

const PASTE: &str = "The owner pastes the prompt into this tab. In your reply show this prompt unchanged in one code block and name the tab to paste it in. It is also on the task card with a copy button. Do not write another prompt. You still monitor: agent_status shows whether it waits, runs or has reported. If no report comes, the owner presses Mark as reported on the card or tells you that it is finished. Then review the result.";
const REPORTED: &str = "The owner marked this work as finished. The worker sent no final report, so check the result itself.";

/// The brief is all the worker gets, so it also says what done means.
pub(super) fn add_done_means(request: &mut Value, stored: Option<&str>) {
    let given = request["doneMeans"]
        .as_str()
        .filter(|t| !t.trim().is_empty());
    let Some(done) = given.or(stored).map(str::to_owned) else {
        return;
    };
    if let Some(brief) = request["brief"].as_str().filter(|b| !b.contains(&done)) {
        request["brief"] = json!(format!("{brief}\n\nDone means: {done}"));
    }
}

/// A worker gets a whole brief or none: says what this request lacks.
pub(super) fn check_brief(args: &Value, stored: Option<&str>) -> Result<(), String> {
    let blank = |text: Option<&str>| text.is_none_or(|t| t.trim().is_empty());
    let missing: Vec<&str> = [
        ("brief", blank(args["brief"].as_str())),
        (
            "doneMeans",
            blank(args["doneMeans"].as_str()) && blank(stored),
        ),
    ]
    .into_iter()
    .filter_map(|(field, lacks)| lacks.then_some(field))
    .collect();
    if missing.is_empty() {
        return Ok(());
    }
    Err(format!(
        "incomplete_brief:{}",
        json!({"missing":missing,"advice":"Nothing started. Send it again with what is missing: \
            brief is the whole task for the worker, doneMeans is what must be true when it is \
            finished. For a task that exists, save doneMeans with task_update."})
    ))
}

/// The workers that have work in this Space now, as another worker reads them.
pub(in super::super) fn beside(
    live: &HashMap<String, Live>,
    lists: &tasks::TaskLists,
    settings: &Settings,
    (space, epoch): (&str, u64),
    without: &[&str],
) -> Vec<String> {
    let mut others: Vec<String> = live
        .iter()
        .filter(|(id, r)| {
            r.space == space
                && r.epoch == epoch
                && !r.hidden
                && !without.contains(&id.as_str())
                && matches!(run_status(r), "running" | "waiting_paste" | "question")
        })
        .map(|(id, r)| {
            let agent = settings.agent_name(&r.provider);
            let number = lists
                .run_task(space, id)
                .map_or(String::new(), |n| format!("#{n} "));
            format!("{} ({agent}, {number}{})", r.name, r.title)
        })
        .collect();
    others.sort();
    others
}

/// New criteria go on the task first, at its current revision. Then the brief
/// matches the task, and an edit by the owner is merged instead of lost.
pub(super) fn criteria_saved(
    c: &Board,
    args: &Value,
    task: Option<&super::super::super::task_list::Task>,
) -> Result<(), String> {
    let given = args["doneMeans"].as_str().map(str::trim);
    let Some((given, task)) = given.filter(|t| !t.is_empty()).zip(task) else {
        return Ok(());
    };
    let id = c.proposal_id(args)?;
    let repeated = c.proposals.contains_key(&id) || c.declined.contains_key(&id);
    if repeated
        || !matches!(c.owner, Owner::Bot(..))
        || task.done_means.as_deref().map(str::trim) == Some(given)
    {
        return Ok(());
    }
    Err(format!(
        "criteria_not_saved:{}",
        json!({"task":task.id,"revision":task.revision,"doneMeans":task.done_means,
            "advice":"Nothing started. Save the new doneMeans with task_update at this revision, \
                keeping what still applies, then send this again without doneMeans."})
    ))
}

impl Live {
    /// The prompt that waits for the person.
    pub(in super::super) fn to_paste(&self) -> Option<&str> {
        self.paste
            .as_deref()
            .filter(|_| run_status(self) == "waiting_paste" && self.paste_state != Some("typing"))
    }

    /// The person gave it its prompt, so it may never report by itself.
    pub(in super::super) fn can_mark_reported(&self) -> bool {
        !self.manual
            && !self.hidden
            && self.report_state.is_none()
            && match run_status(self) {
                "waiting_paste" => self.to_paste().is_some(),
                "running" => self.handed.is_some(),
                _ => false,
            }
    }

    /// What the chat reads about such a worker; `prompt` only for one worker.
    pub(in super::super) fn add_by_hand(&self, row: &mut Value, prompt: bool) {
        if self.can_mark_reported() {
            row["byHand"] = json!(true);
            if let Some(since) = self.quiet_since() {
                row["quietSince"] = json!(since);
            }
        }
        if let Some(text) = self.to_paste().filter(|_| prompt) {
            row["prompt"] = json!(text);
            row["advice"] = json!(PASTE);
        }
    }
}

fn waits(run: &Live, task: u32) -> Option<Value> {
    let mut reply = json!({"status":"waiting_paste","name":run.name,"task":task});
    run.to_paste()?;
    run.add_by_hand(&mut reply, true);
    Some(reply)
}

/// What a second assignment of the same work needs to answer.
pub(super) struct Again<'a> {
    pub(super) space: &'a str,
    pub(super) space_name: &'a str,
    pub(super) root: &'a str,
    pub(super) epoch: u64,
    pub(super) owner: &'a Owner,
    pub(super) team: &'a Team,
    pub(super) settings: &'a Settings,
    pub(super) cli: Option<&'a str>,
}

/// The work already has a tab that waits for its prompt: a new start would be
/// refused, so the prompt there is replaced and handed out again.
pub(super) fn again(
    at: &Again<'_>,
    op: &str,
    args: &Value,
    live: &mut HashMap<String, Live>,
    lists: &tasks::TaskLists,
    current: impl Fn(&Live) -> bool,
) -> Result<Option<Value>, String> {
    let task = args["task"].as_u64();
    let provider = args["provider"]
        .as_str()
        .map(|name| at.settings.agent_id(name).unwrap_or_else(|| name.into()));
    let found = live.iter().find_map(|(id, run)| {
        let own = lists.run_task(at.space, id)?;
        let same = task.is_none_or(|n| n == u64::from(own))
            && match op {
                "agent_spawn" => task.is_some() && provider.as_ref() == Some(&run.provider),
                _ => args["name"] == run.name,
            };
        (same
            && run.to_paste().is_some()
            && run.coordinator.as_ref() == Some(at.owner)
            && current(run))
        .then(|| (own, id.clone()))
    });
    let Some((task, id)) = found else {
        return Ok(None);
    };
    let starting = start_facts::Starting {
        space: at.space,
        epoch: at.epoch,
        task,
        run: &id,
        origin: None,
        checkout: live.get(&id).and_then(|run| run.talk.checkout.clone()),
        continues: false,
    };
    let facts = start_facts::start_facts(
        starting,
        live,
        &[],
        lists,
        at.settings,
        at.team.sub_levels(),
    );
    let run = live.get_mut(&id).ok_or("not_found")?;
    let mut request = args.clone();
    let stored = lists
        .task(at.space, task)
        .and_then(|t| t.done_means.clone());
    check_brief(args, stored.as_deref())?;
    add_done_means(&mut request, stored.as_deref());
    let member = Member {
        provider: run.provider.clone(),
        model: run.model.clone(),
        title: Some(run.title.clone()),
        tab_name: run.name.clone(),
        brief: request["brief"].as_str().ok_or("invalid_params")?.into(),
        role: run.role.clone(),
        ..Default::default()
    };
    let scope = ReviewScope {
        space: at.space_name,
        root: at.root,
        session: "",
        epoch: at.epoch,
        coordinator: Some(at.owner.clone()),
        cli: at.cli,
    };
    let mut review = review(&scope, at.team, at.settings, &[member], &[None])?;
    review.complete(0, facts);
    run.brief = review.members.remove(0).brief;
    run.paste = Some(run.brief.clone());
    run.paste_state = None;
    run.updated_at = clock();
    Ok(waits(run, task))
}

impl Workers {
    /// The newest worker of a task, while it waits for its prompt.
    pub(in super::super) fn waits_for_paste(&self, space: &str, task: u32) -> Option<Value> {
        let run = self.tasklists.task(space, task)?.runs.last()?;
        waits(self.live.get(run)?, task)
    }

    /// The person's two answers for a prompt they paste themselves.
    pub(in super::super) fn settle_by_hand(
        &mut self,
        view: &HostView,
        meta: &SpaceMeta,
        action: &Action,
    ) -> Result<(), String> {
        if !view.permissions.allows(Permission::Assign) {
            return Err("permission denied".into());
        }
        match action {
            Action::DismissBrief { run_id, revision } => {
                self.dismiss_brief(view, run_id, *revision)
            }
            Action::MarkReported { run_id, revision } => {
                self.mark_reported(meta, run_id, *revision)
            }
            _ => Err("invalid_params".into()),
        }
    }

    /// Reports for a worker that cannot, on the path of its own report.
    fn mark_reported(
        &mut self,
        meta: &SpaceMeta,
        run_id: &str,
        revision: u64,
    ) -> Result<(), String> {
        let epoch = u64::from(meta.orchestration.unwrap_or_default().activation_epoch);
        let root = meta.root.as_deref().unwrap_or_default();
        let list = self.tasklists.tasks(&meta.id);
        let leader = parts::leader(&self.live, list, run_id);
        let task = self.tasklists.run_task(&meta.id, run_id);
        let run = self
            .live
            .get_mut(run_id)
            .filter(|r| r.space == meta.id && r.epoch == epoch && r.revision == revision)
            .filter(|r| r.can_mark_reported())
            .ok_or("stale_context")?;
        let bot = self.bots.get_mut(&meta.id);
        let bound = bot.as_ref().is_some_and(|b| {
            b.current(&meta.id, root, epoch) && run.coordinator.as_ref() == Some(&b.owner)
        }) || self
            .coordinators
            .get(&meta.id)
            .is_some_and(|c| c.live && run.coordinator == Some(Owner::Terminal(c.pty)));
        let message = match &run.report {
            Some(last) => format!("{REPORTED} Its last progress: {last}"),
            None => REPORTED.to_owned(),
        };
        worker_call(
            "task_report",
            &json!({"message":message,"state":"done"}),
            meta,
            (run_id.to_owned(), run),
            (&mut self.tasks, &mut self.tasklists),
            (&mut self.report_seq, bot),
            (bound || leader.is_some(), leader.is_some()),
        )?;
        parts::pass_on(&mut self.live, leader, run_id, task);
        Ok(())
    }
}

#[cfg(test)]
#[path = "by_hand_tests.rs"]
mod tests;
