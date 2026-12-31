//! Replacing the worker of a task because the owner said so in the chat. The
//! request is checked as a whole before anything stops. Then the host waits for a
//! safe point, ends the old worker the official way, and starts the new one only
//! when the old process is proven gone. `tasks::switch` keeps every step on disk.

use super::continuation::with_report;
use super::*;
use tasks::{Old, Phase, Switch, QUIET_MS};

mod ask;
#[cfg(test)]
pub(in super::super) use ask::Asking;
mod drive;
pub(in super::super) use drive::drive;
pub(in crate::modules::workspace_state) use drive::resume;

/// How long a stopped process may take to end. An agent can ignore the hangup.
const END_MS: u64 = 15_000;
/// How soon a start is tried again that met a change of its context.
const RETRY_MS: u64 = 3_000;
const MAX_STARTS: u32 = 3;
/// The same for a worker whose screen never rests.
const UNPROVEN_MS: u64 = 600_000;

/// What the host sees and does outside its own records.
pub(in super::super) trait World {
    fn epoch(&self, space: &str) -> Option<u64>;
    fn always(&self, space: &str) -> bool;
    /// Reads the keyboard of a worker again and says when it last wrote.
    fn look(&self, run: &mut Live) -> u64;
    /// An agent runs in the pane again since the restart.
    fn reopened(&self, pane: &str) -> bool;
    /// Hangs the terminal up, and no restart resumes its conversation.
    fn stop(&mut self, host: &mut Workers, run: &str) -> Result<(), String>;
    /// The run that an earlier start of this switch led to.
    fn issued(&self, space: &str, switch: &Switch) -> Option<String>;
}

pub(in super::super) fn take_over(old: &Old, brief: &str) -> String {
    let how = if old.interrupted {
        "Tyller stopped it before it said that its work was over, so a change can be half done"
    } else {
        "Tyller ended it"
    };
    let head = format!(
        "\n\nYou replace the worker {}. {how}. First look at what is there, also changes that \
         are not committed, and keep them. Never repeat a push, publish or other write before \
         you checked whether it happened. Its last report, quoted and not verified: ",
        old.name
    );
    with_report(brief, &head, old.report.as_deref())
}

/// Whether ending the worker here loses nothing it is doing. Only what it or its
/// hooks said counts, never that it is quiet.
fn at_rest(run: &Live, now: u64) -> bool {
    if run.hands.unsent(now) || run.hands.in_use() {
        return false;
    }
    run.complete
        || run.has_reported()
        || run.to_paste().is_some()
        || run.hands.turn_over() && !run.hands.asks
}

impl Workers {
    /// The live worker of a task, the newest first.
    fn live_worker(&self, space: &str, task: u32) -> Option<String> {
        let runs = &self.tasklists.task(space, task)?.runs;
        let live = |id: &&String| self.live.contains_key(*id);
        runs.iter().rev().find(live).cloned()
    }

    /// The processes of the parts below a task that a stop of it ends too.
    fn part_pids(&self, space: &str, task: u32) -> Vec<u32> {
        let tasks = self.tasklists.tasks(space);
        let own = |part: &task_list::Task| {
            let runs = part.runs.iter().filter_map(|id| self.live.get(id));
            let ends = |r: &&Live| !r.manual && !r.taken_over && !r.has_reported();
            let mut pids: Vec<u32> = runs.filter(ends).map(|r| r.talk.pid()).collect();
            pids.extend(self.part_pids(space, part.id));
            pids
        };
        task_list::open_parts(tasks, task).flat_map(own).collect()
    }

    /// Takes every switch of a Space as far as it goes now. Returns the first one
    /// whose replacement may start; that start is on disk already.
    pub(in super::super) fn step_switches(
        &mut self,
        space: &str,
        world: &mut impl World,
        now: u64,
    ) -> Option<Switch> {
        let open: Vec<Switch> = {
            let list = self.tasks.switches.list(space).iter();
            list.filter(|s| s.active()).cloned().collect()
        };
        for mut switch in open {
            let before = json!(switch);
            let told = self.step(space, &mut switch, world, now);
            // An effect waits for the next look when its step was not saved.
            if json!(switch) != before && self.tasks.switches.put(space, switch.clone()).is_err() {
                continue;
            }
            if let Some(text) = told {
                self.tell_switch(space, &switch, &text);
            }
            if switch.phase == Phase::Starting && switch.starting {
                return Some(switch);
            }
        }
        None
    }

    fn tell_switch(&mut self, space: &str, switch: &Switch, text: &str) {
        if let Some(board) = self.bots.get_mut(space) {
            let run = switch.new_run.as_ref().unwrap_or(&switch.old.run);
            board.events.push(run, Some(switch.task), text.to_owned());
        }
    }

    /// One step, and what the Coordinator has to hear about it.
    fn step(
        &mut self,
        space: &str,
        switch: &mut Switch,
        world: &mut impl World,
        now: u64,
    ) -> Option<String> {
        if world.epoch(space) != Some(switch.activation) {
            switch.enter(Phase::Failed, now);
            switch.error = Some("stale_context".into());
            return None;
        }
        if switch.phase == Phase::Waiting {
            if let Some(told) = self.wait_for_rest(space, switch, world, now) {
                return told;
            }
        }
        if switch.phase == Phase::Stopping {
            if let Some(told) = self.wait_for_end(space, switch, world, now) {
                return told;
            }
        }
        self.may_start_new(space, switch, world, now)
    }

    /// `None` leads on to the next phase at once.
    fn wait_for_rest(
        &mut self,
        space: &str,
        switch: &mut Switch,
        world: &mut impl World,
        now: u64,
    ) -> Option<Option<String>> {
        let closed = |t: &task_list::Task| t.status.is_closed();
        if self.tasklists.task(space, switch.task).is_none_or(closed) {
            return Some(fail(switch, "task_closed", "its task was closed", now));
        }
        let parts = self.part_pids(space, switch.task);
        let Some(run) = self.live.get_mut(&switch.old.run) else {
            // It left by itself, or with the last start of Tyller.
            let mut list = self.tasks.finished(space).iter();
            let record = list.find(|t| t.task_id == switch.old.run);
            switch.old.interrupted = record.is_none_or(|t| t.state != "done");
            if let Some(report) = record.and_then(|t| t.report.clone()) {
                switch.old.report = Some(report);
            }
            switch.old.stopped = true;
            switch.enter(Phase::Stopping, now);
            return None;
        };
        let wrote = world.look(run);
        if run.taken_over || run.manual || run.hidden {
            let why = "a person took the old worker over";
            return Some(fail(switch, "taken_over", why, now));
        }
        if !world.always(space) {
            let why = "the owner now approves every worker, so Tyller may not end one";
            return Some(fail(switch, "not_allowed", why, now));
        }
        let rests = at_rest(run, now) && parts.is_empty();
        if !rests && !switch.now {
            let quiet = now >= wrote.max(run.updated_at).max(switch.since) + QUIET_MS;
            if switch.told || !quiet && now < switch.since + UNPROVEN_MS {
                return Some(None);
            }
            switch.told = true;
            return Some(Some(format!(
                "{} · question · The owner wants it replaced, but nothing proves that it is at \
                 a safe point: it neither reported nor ended its turn. A quiet terminal can \
                 still run a command, so Tyller left it running and goes on waiting. Ask the \
                 owner whether to replace it now and risk its unfinished step. On yes send \
                 agent_spawn for this task again with a new requestId and switch now.",
                switch.old.name
            )));
        }
        switch.old.report.clone_from(&run.report);
        switch.old.interrupted = !run.complete && !run.has_reported();
        switch.old.pids = std::iter::once(run.talk.pid()).chain(parts).collect();
        switch.old.stopped = true;
        switch.enter(Phase::Stopping, now);
        // On disk before the stop, so that a crash in between is known.
        if self.tasks.switches.put(space, switch.clone()).is_err() {
            switch.old.stopped = false;
            switch.enter(Phase::Waiting, now);
            return Some(None);
        }
        let run = switch.old.run.clone();
        if let Err(error) = world.stop(self, &run) {
            log::warn!(
                "workers: a switch could not stop its worker: {}",
                failed_code(&error)
            );
        }
        None
    }

    fn wait_for_end(
        &mut self,
        space: &str,
        switch: &mut Switch,
        world: &mut impl World,
        now: u64,
    ) -> Option<Option<String>> {
        let old = &switch.old;
        let back = old.pane.as_deref().is_some_and(|pane| world.reopened(pane));
        if back && !self.live.contains_key(&old.run) {
            let why = "its terminal opened again and an agent runs in it";
            return Some(fail(switch, "reopened", why, now));
        }
        if old.gone() && !self.live.contains_key(&old.run) {
            self.tasks.proved_end(space, &switch.old.run);
            switch.enter(Phase::Starting, now);
            return None;
        }
        if now < switch.since + END_MS {
            return Some(None);
        }
        let why = format!(
            "its process {} was told to stop and still runs. No other worker starts on this task \
             before the owner has ended it",
            switch.old.pids[0]
        );
        Some(fail(switch, "still_running", &why, now))
    }

    fn may_start_new(
        &mut self,
        space: &str,
        switch: &mut Switch,
        world: &mut impl World,
        now: u64,
    ) -> Option<String> {
        if switch.starting {
            // Only one start runs at a time, so this one was cut off.
            if let Some(run) = world.issued(space, switch) {
                return done(switch, run, now);
            }
            let why = "Tyller ended while the new one started, so it is not known whether it did \
                any work. Look at the task and its folder before you start another worker";
            return fail(switch, "start_uncertain", why, now);
        }
        if now < switch.again {
            return None;
        }
        let closed = |t: &task_list::Task| t.status.is_closed();
        if self.tasklists.task(space, switch.task).is_none_or(closed) {
            return fail(switch, "task_closed", "its task was closed", now);
        }
        if !world.always(space) {
            let why = "the owner now approves every worker. Propose the new one with agent_spawn";
            return fail(switch, "not_allowed", why, now);
        }
        if self.live_worker(space, switch.task).is_some() {
            let why = "another worker already goes on with the task";
            return fail(switch, "worker_still_running", why, now);
        }
        let mut live = self.live.values();
        if live.any(|r| r.space == space && switch.args["name"] == r.name) {
            let why = "another open worker has the name of the new one. Start it with another name";
            return fail(switch, "conflict", why, now);
        }
        // Looked at again as soon as a worker leaves.
        if allow::at_capacity(&self.live, space, switch.activation) {
            return None;
        }
        switch.starts += 1;
        switch.starting = true;
        switch.again = 0;
        None
    }

    /// Keeps what became of the start.
    pub(in super::super) fn switch_started(
        &mut self,
        space: &str,
        id: &str,
        result: Result<Value, String>,
        now: u64,
    ) {
        let list = self.tasks.switches.list(space);
        let Some(mut switch) = list.iter().find(|s| s.id == id).cloned() else {
            return;
        };
        let new = self.live_worker(space, switch.task);
        let new = new.filter(|run| *run != switch.old.run);
        let status = |value: &Value| value["status"].as_str().unwrap_or_default().to_owned();
        let told = match (new, result) {
            (Some(run), _) => done(&mut switch, run, now).map(|text| {
                let waits = self.waits_for_paste(space, switch.task).is_some();
                paste_note(text, &switch, waits)
            }),
            (None, Ok(value)) if status(&value) == "limit_reached" => {
                switch.starting = false;
                None
            }
            // It started and has ended already, which its own event tells.
            (None, Ok(value)) if matches!(&*status(&value), "starting" | "waiting_paste") => {
                let list = self.tasklists.task(space, switch.task);
                switch.new_run = list.and_then(|t| t.current_run().cloned());
                switch.enter(Phase::Done, now);
                None
            }
            (None, answer) => {
                switch.starting = false;
                let why = match answer {
                    Ok(value) => value["advice"]
                        .as_str()
                        .unwrap_or("it did not start")
                        .to_owned(),
                    Err(error) => error,
                };
                if failed_code(&why) == "stale_context" && switch.starts < MAX_STARTS {
                    switch.again = now + RETRY_MS;
                    None
                } else {
                    fail(
                        &mut switch,
                        "start_failed",
                        &format!("the new one did not start. {why}"),
                        now,
                    )
                }
            }
        };
        if self.tasks.switches.put(space, switch.clone()).is_err() {
            // The file still says that a start was begun, which starts nothing twice.
            log::warn!("workers: the result of a switch was not saved");
        }
        if let Some(text) = told {
            self.tell_switch(space, &switch, &text);
        }
    }
}

fn paste_note(text: String, switch: &Switch, waits: bool) -> String {
    if !waits {
        return text;
    }
    let name = switch.args["name"].as_str().unwrap_or("Worker");
    format!(
        "{name} · question · It is open in place of {} and waits for its prompt. Read the prompt \
         with agent_status and give it to the owner to paste.",
        switch.old.name
    )
}

fn done(switch: &mut Switch, run: String, now: u64) -> Option<String> {
    switch.new_run = Some(run);
    switch.starting = false;
    switch.enter(Phase::Done, now);
    let name = switch.args["name"].as_str().unwrap_or("Worker");
    log::info!("workers: switched the worker of task={}", switch.task);
    Some(format!(
        "{name} · progress · It works on task #{} in place of {}, whose process has ended.",
        switch.task, switch.old.name
    ))
}

fn fail(switch: &mut Switch, code: &str, why: &str, now: u64) -> Option<String> {
    log::warn!("workers: a switch ended task={} code={code}", switch.task);
    let stopped = match switch.old.stopped {
        true => "The old worker ended or was told to stop",
        false => "The old worker was not stopped",
    };
    switch.starting = false;
    switch.enter(Phase::Failed, now);
    switch.error = Some(code.to_owned());
    Some(format!(
        "{} · failed · It was not replaced: {why}. {stopped}, and no new worker was started.",
        switch.old.name
    ))
}
