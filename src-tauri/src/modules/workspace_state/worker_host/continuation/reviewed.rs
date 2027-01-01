//! The one worker a review may continue, also after its process, its place in
//! the short list or the whole app has ended.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]
use super::super::super::coordinator_bot::delegation::{self as book, Claim, Kept};
use super::*;
use std::path::{Path, PathBuf};

const TAKEN: &str = "a person took this worker over";
const OPEN_AGAIN: &str = "an agent runs in its tab again, so check it in its tab first";
const NO_RECORD: &str = "nothing proves which conversation this worker had";
const NO_FOLDER: &str = "the old worker's folder is gone";
const INTERRUPTED: &str = "an earlier follow-up was interrupted and may have started";
const MAX_BRIEF: usize = 8192;

/// What the host resolved for a review before it proposes the next run.
pub(in super::super) struct Prior {
    pub(in super::super) run: String,
    /// Why the old conversation must not go on, beyond the usual checks.
    pub(in super::super) why: Option<&'static str>,
    result: Option<String>,
}

pub(in super::super) enum Reviewed {
    Go(Prior),
    /// Nothing may start. The answer says why and what is left.
    Answer(Value),
}

fn blocked(reason: &str) -> Reviewed {
    Reviewed::Answer(json!({
        "status": "blocked", "outcome": "blocked", "reason": reason,
        "advice": "agent_spawn with newWorker true on this task may check the existing result \
            read-only. Ask the owner before any write is repeated.",
    }))
}

/// The brief, `head` and the old report as a quote, cut to fit. The brief alone
/// when not even `head` fits.
pub(in super::super) fn with_report(brief: &str, head: &str, report: Option<&str>) -> String {
    let report = report.unwrap_or("unknown");
    let mut end = report.len().min(1500);
    loop {
        while !report.is_char_boundary(end) {
            end -= 1;
        }
        let text = format!("{brief}{head}{}", json!(&report[..end]));
        if text.len() <= MAX_BRIEF {
            return text;
        }
        if end == 0 {
            return brief.to_owned();
        }
        end = end.saturating_sub(text.len() - MAX_BRIEF);
    }
}

impl Prior {
    /// A new conversation knows nothing, so it gets the old result as a quote.
    pub(in super::super) fn brief(&self, brief: &str) -> String {
        let head = "\n\nA worker did part of this before. First check what exists, read-only. \
            Never repeat a push, publish or other write unless this brief says the owner \
            approved repeating it. Its last report, quoted and not verified: ";
        with_report(brief, head, self.result.as_deref())
    }
}

impl Past {
    /// A review picks its exact run. Otherwise the name decides.
    pub(in super::super) fn picked(&self, prior: Option<&Prior>, name: &Value) -> bool {
        match prior {
            Some(prior) => prior.run == self.run,
            None => !self.recalled && *name == self.name,
        }
    }

    fn keep(&self, task: u32, left: bool) -> Kept {
        Kept {
            task,
            name: self.name.clone(),
            provider: self.provider.clone(),
            model: self.model.clone(),
            role: self.role.clone(),
            owner_session: self.owner_session.clone(),
            place: (self.tab, self.pane, self.pty),
            pid: self.talk.ended.pid(),
            root: self.talk.root.clone(),
            checkout: self.talk.checkout.as_ref().map(|c| json!(c)),
            session: self.talk.proven().map(str::to_owned),
            taken_over: self.taken_over,
            left,
            at: clock(),
        }
    }

    fn recall(run: &str, owner: &Owner, kept: Kept) -> Option<Self> {
        let Owner::Bot(key, epoch) = owner else {
            return None;
        };
        let mut talk = Talk::new(&kept.root, Ended::earlier(kept.pid));
        talk.checkout = kept.checkout.and_then(|c| serde_json::from_value(c).ok());
        if let Some(id) = &kept.session {
            talk.seen(id);
        }
        let (tab, pane, pty) = kept.place;
        Some(Self {
            run: run.to_owned(),
            space: key.id.clone(),
            epoch: *epoch,
            coordinator: Some(owner.clone()),
            tab,
            pane,
            pty,
            name: kept.name,
            provider: kept.provider,
            model: kept.model,
            role: kept.role,
            owner_session: kept.owner_session,
            taken_over: kept.taken_over,
            busy: false,
            settled: true,
            in_use: false,
            recalled: true,
            talk,
        })
    }
}

impl Workers {
    /// Saves what a later review needs. The caller holds the workspace lock.
    pub(in super::super) fn keep_workers(&mut self, path: &Path) {
        for past in std::mem::take(&mut self.left) {
            if let Some(task) = self.tasklists.run_task(&past.space, &past.run) {
                book::keep(
                    path,
                    past.coordinator.as_ref(),
                    &past.run,
                    past.keep(task, true),
                );
            }
        }
        for (id, run) in &mut self.live {
            if run.talk.kept || !matches!(run.coordinator, Some(Owner::Bot(..))) {
                continue;
            }
            let task = self.tasklists.run_task(&run.space, id);
            if let Some(task) = task {
                let mut past = Past::any(id, run);
                past.taken_over |= run.manual || run.hidden;
                book::keep(path, past.coordinator.as_ref(), id, past.keep(task, false));
                run.talk.kept = true;
            }
        }
    }

    /// The worker lost in a restart that an ordinary assignment on its task names.
    /// It goes on under the same checks as in a review.
    pub(in super::super) fn lost_run(&self, space: &str, args: &Value) -> Option<String> {
        let name = args["name"].as_str()?;
        let task = u32::try_from(args["task"].as_u64()?).ok()?;
        let known = self
            .live
            .values()
            .any(|r| r.space == space && r.name == name)
            || self
                .exited
                .iter()
                .any(|p| p.space == space && p.name == name && !p.recalled);
        let finished = self.tasks.finished(space);
        let lost = |run: &&String| {
            finished.iter().any(|t| {
                t.task_id == **run && t.tab_name == name && t.state == "unknown" && t.pane.is_some()
            })
        };
        let task = self.tasklists.task(space, task).filter(|_| !known)?;
        task.runs.iter().rev().find(lost).cloned()
    }

    /// Finds the exact worker under review, whatever its name is now.
    /// `open` tells whether an agent runs in a pane, a plain shell is none.
    pub(in super::super) fn reviewed(
        &mut self,
        path: &Path,
        owner: &Owner,
        (run, args): (&str, &Value),
        open: impl Fn(u32) -> bool,
    ) -> Result<Reviewed, String> {
        let Owner::Bot(key, epoch) = owner else {
            return Err("permission_denied".into());
        };
        let space = key.id.as_str();
        let task = args["task"]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .ok_or("invalid_params")?;
        self.keep_workers(path);
        let (kept, claim) = book::recall(path, key, *epoch, run);
        let claim = claim.filter(|c| c.task == task);
        if let Some(answer) = self.successor(space, task, run, args, claim.as_ref())? {
            return Ok(Reviewed::Answer(answer));
        }
        if let Some(live) = self.live.get(run) {
            if live.taken_over || live.manual || live.hidden {
                return Ok(blocked(TAKEN));
            }
        }
        let record = self.tasks.finished(space).iter().find(|t| t.task_id == run);
        let result = match self.live.get(run) {
            Some(live) => live.report.clone(),
            None => record.and_then(|t| t.report.clone()),
        };
        let mut why = None;
        if self.past(run).is_none() {
            let Some(kept) = kept.filter(|k| k.task == task) else {
                return Ok(blocked(NO_RECORD));
            };
            // Without its own exit record, only a run lost in a restart may go on.
            let lost = record.is_some_and(|t| t.state == "unknown" && t.pane.is_some());
            if kept.taken_over || !kept.left && !lost {
                return Ok(blocked(TAKEN));
            }
            // The end of a worker lost in a restart was never seen.
            if !kept.left && open(kept.place.1) {
                return Ok(blocked(OPEN_AGAIN));
            }
            if !Path::new(&kept.root).is_dir() {
                why = Some(NO_FOLDER);
            }
            let past = Past::recall(run, owner, kept).ok_or("stale_context")?;
            leave::remember(&mut self.exited, past);
        }
        if claim.is_some() {
            why = Some(INTERRUPTED);
        }
        if why.is_some() {
            for past in self.exited.iter_mut().filter(|p| p.run == run) {
                past.talk.lose();
                if why == Some(NO_FOLDER) {
                    past.talk.checkout = None;
                }
            }
        }
        if claim.is_some() {
            return Ok(blocked(INTERRUPTED));
        }
        Ok(Reviewed::Go(Prior {
            run: run.to_owned(),
            why,
            result,
        }))
    }

    /// One review leads to one next worker. A second one gets that worker.
    fn successor(
        &self,
        space: &str,
        task: u32,
        run: &str,
        args: &Value,
        claim: Option<&Claim>,
    ) -> Result<Option<Value>, String> {
        let list = self.tasklists.task(space, task).ok_or("not_found")?;
        let newer = list.runs.iter().rev().take_while(|id| *id != run);
        let live = newer.filter(|id| self.live.get(*id).is_some_and(|r| !r.has_reported()));
        let next = match claim {
            Some(c) => c.successor.as_ref(),
            None => live.last(),
        };
        if let Some(next) = next.filter(|id| *id != run) {
            // Only the owner can give this one its prompt.
            if let Some(mut waits) = self.waits_for_paste(space, task) {
                waits["runId"] = json!(next);
                return Ok(Some(waits));
            }
            let name = self.live.get(next).map(|r| r.name.as_str());
            return Ok(Some(
                json!({"status":"already_continued","runId":next,"name":name,"task":task}),
            ));
        }
        let Some(board) = self.bots.get(space) else {
            return Ok(None);
        };
        let own = board.proposal_id(args)?;
        let waits = board
            .waiting(clock(), &own)
            .any(|m| m.origin.as_deref() == Some(run) && m.task == Some(task));
        Ok(waits.then(|| json!({"status":"already_proposed","task":task})))
    }
}

/// The durable claim on an old worker while its successor starts.
pub(in super::super) struct Begun {
    path: PathBuf,
    owner: Option<Owner>,
    origin: Option<String>,
}

impl Begun {
    pub(in super::super) fn new(path: &Path, owner: Option<&Owner>, member: &Member) -> Self {
        let begun = Self {
            path: path.to_owned(),
            owner: owner.cloned(),
            origin: member.origin.clone().filter(|_| member.task.is_some()),
        };
        begun.save(member.task.map(|task| Claim {
            task,
            successor: None,
        }));
        begun
    }

    pub(in super::super) fn started(&self, task: u32, run: &str) {
        self.save(Some(Claim {
            task,
            successor: Some(run.to_owned()),
        }));
    }

    /// Nothing started, so the old worker is free again.
    pub(in super::super) fn undo(&self) {
        self.save(None);
    }

    pub(in super::super) fn stale(&self) -> String {
        self.undo();
        "stale_context".into()
    }

    fn save(&self, claim: Option<Claim>) {
        if let Some(origin) = &self.origin {
            book::claim(&self.path, self.owner.as_ref(), origin, claim);
        }
    }
}

#[cfg(test)]
mod tests;
