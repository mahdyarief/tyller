//! What the Coordinator reads about a task: its last attempt, what is still
//! missing and who acts next. Evidence the host does not have reads `unknown`.

use super::*;

const MAX_REPORT: usize = 240;
/// The private socket takes 64 KiB a message. The newest tasks keep their text.
const MAX_ROWS_BYTES: usize = 52 * 1024;
const UNKNOWN: &str = "unknown";
/// Automatic turns need both revisions of every task.
const SHORT: [&str; 6] = [
    "id",
    "title",
    "status",
    "revision",
    "personRevision",
    "next",
];

/// The runs of one Space. A live run the Coordinator may not see stays hidden,
/// also when an older record of it exists.
pub(in super::super) struct Attempts<'a> {
    pub seen: HashMap<&'a str, &'a Live>,
    pub live: &'a HashMap<String, Live>,
    pub finished: &'a [Task],
}

impl Attempts<'_> {
    fn row(&self, task: &ListTask, redact: &impl Fn(&str) -> String) -> Option<Value> {
        let id = task.current_run()?;
        let mut row = json!({"runId":id,"state":UNKNOWN,"at":UNKNOWN,"report":UNKNOWN,
            "older":task.runs.len() - 1});
        let past = || self.finished.iter().find(|t| t.task_id == *id);
        let (name, state, at, report) = if let Some(run) = self.seen.get(id.as_str()) {
            (&run.name, run_status(run), run.updated_at, &run.report)
        } else if let Some(past) = past().filter(|_| !self.live.contains_key(id)) {
            (
                &past.tab_name,
                past.state.as_str(),
                past.ended_at,
                &past.report,
            )
        } else {
            return Some(row);
        };
        row["name"] = json!(name);
        row["state"] = json!(state);
        row["at"] = json!(at);
        if !task.status.is_closed() {
            match report.as_deref() {
                Some(report) => shorten(&mut row, &redact(report)),
                None => row["lastReport"] = json!(self.told(task, redact)),
            }
        }
        Some(row)
    }

    /// What an earlier worker reported, when the last one left without a report.
    fn told(&self, task: &ListTask, redact: &impl Fn(&str) -> String) -> Option<Value> {
        let told = |run: &String| {
            let past = self.finished.iter().find(|t| t.task_id == *run)?;
            Some((past, past.report.as_deref()?))
        };
        let mut runs = task.runs.iter().rev();
        let (past, report) = runs
            .by_ref()
            .filter(|run| !self.live.contains_key(*run))
            .find_map(told)?;
        let mut row = json!({"runId":past.task_id,"name":past.tab_name,"at":past.ended_at});
        shorten(&mut row, &redact(report));
        Some(row)
    }

    /// The whole report of a worker that is gone. A later run of the same name
    /// that left without one does not hide it.
    pub(in super::super) fn ended(&self, tasks: &[ListTask], name: &str) -> Option<Value> {
        let gone = |t: &&Task| t.tab_name == name && !self.live.contains_key(&t.task_id);
        let mut past: Vec<_> = self.finished.iter().filter(gone).collect();
        past.sort_by_key(|t| t.ended_at);
        let last = *past.last()?;
        let told = past.iter().rev().find(|t| t.report.is_some());
        let told = told.copied().unwrap_or(last);
        let of = |run: &String| tasks.iter().find(|t| t.runs.contains(run)).map(|t| t.id);
        let mut row = json!({"runId":told.task_id,"name":name,"title":told.title,"ended":true,
            "status":told.state,"at":told.ended_at,"report":told.report,"artifact":told.artifact,
            "provider":told.provider,"model":told.model,"task":of(&told.task_id)});
        if told.task_id != last.task_id {
            row["later"] = json!({"runId":last.task_id,"status":last.state,"at":last.ended_at,
                "task":of(&last.task_id)});
        }
        Some(row)
    }

    fn running(&self, task: &ListTask) -> Option<&Live> {
        self.seen.get(task.current_run()?.as_str()).copied()
    }

    fn next(&self, task: &ListTask) -> Option<&'static str> {
        if task.status.is_closed() {
            return None;
        }
        if task.proposed || task.status == Status::NeedsYou {
            return Some("owner");
        }
        let run = self.running(task);
        Some(match run.map(run_status) {
            Some("waiting_paste") if run.is_some_and(|r| r.paste_state != Some("typing")) => {
                "owner"
            }
            Some("running" | "waiting_paste") => "worker",
            _ => "coordinator",
        })
    }

    #[cfg(test)]
    pub(in super::super) fn describe(&self, task: &ListTask) -> Value {
        self.filtered(task, &str::to_owned)
    }

    fn filtered(&self, task: &ListTask, redact: &impl Fn(&str) -> String) -> Value {
        let mut row = json!({"id":task.id,"title":task.title,"status":task.status.as_str(),
            "revision":task.revision,"personRevision":task.person_revision,
            "doneMeans":task.done_means,"parentTask":task.parent_task,"decision":task.decision,
            "updatedAt":task.updated_at,"verdict":task.verdict().unwrap_or(UNKNOWN)});
        if task.by_worker {
            row["byWorker"] = json!(true);
        }
        if let Some(flow) = &task.flow {
            add_flow(&mut row, task, flow, true);
        }
        if let Some(attempt) = self.row(task, redact) {
            row["attempt"] = attempt;
        }
        if let Some(next) = self.next(task) {
            row["next"] = json!(next);
            row["missing"] = json!(missing(task));
            row["note"] = json!(task.note);
            row["setBy"] = json!(task.set_by);
        }
        // The model has no clock.
        let now = clock();
        if let Some(until) = task.snoozed(now) {
            row["snoozedHours"] = json!((until - now).div_ceil(3_600_000));
        }
        row
    }
}

fn shorten(row: &mut Value, report: &str) {
    let short = task_list::one_line(report, MAX_REPORT);
    if short.ends_with('…') && !report.trim_end().ends_with('…') {
        row["reportCut"] = json!(true);
    }
    row["report"] = json!(short);
}

fn missing(task: &ListTask) -> &'static str {
    match task.decision.as_ref().filter(|_| task.pending()) {
        Some(d) if d.confirm => "owner_confirmation",
        Some(_) => "owner_answer",
        None if task.proposed => "approval",
        None if task
            .flow
            .as_ref()
            .is_some_and(|flow| !flow.non_code() && flow.missing_parts()) =>
        {
            "current_part_commits"
        }
        None if task.flow.as_ref().is_some_and(|f| f.awaiting_integration()) => "integration",
        None if task.reported_run.is_some() && task.reported_run.as_ref() == task.current_run() => {
            "check_against_done_means"
        }
        None => "result",
    }
}

/// The records of an earlier session. What still ran then is unknown now.
pub(in super::super) fn saved(path: &Path) -> Vec<Task> {
    let mut entries = read(path);
    for task in &mut entries {
        if task.state == "running" {
            task.state = "unknown".into();
        }
        // Earlier versions saved this in place of a report.
        if task.report.as_deref() == Some("Check the worker terminal before restarting this task.")
        {
            task.report = None;
        }
    }
    entries
}

/// Leaves out the text of the longest unchanged tasks when the list gets too long.
fn fit(rows: &mut [Value], max: usize) {
    let size = |v: &Value| v.to_string().len() + 1;
    let mut total: usize = rows.iter().map(size).sum();
    let mut order: Vec<_> = (0..rows.len()).collect();
    order.sort_by_key(|&i| rows[i]["updatedAt"].as_u64());
    for &i in &order {
        if total <= max {
            break;
        }
        let row = &mut rows[i];
        let before = size(row);
        if row["note"].is_string() {
            row["note"] = Value::Null;
        }
        if row["plan"].is_object() {
            row["plan"] = Value::Null;
        }
        if row["attempt"]["report"].is_string() {
            row["attempt"]["report"] = Value::Null;
            row["attempt"]["reportCut"] = json!(true);
        }
        if row["attempt"]["lastReport"].is_object() {
            row["attempt"]["lastReport"] = Value::Null;
            row["attempt"]["reportCut"] = json!(true);
        }
        total -= before.saturating_sub(size(row));
    }
    // A full list has no room for more than what names a task and its state.
    for i in order {
        if total <= max {
            break;
        }
        let before = size(&rows[i]);
        if let Some(row) = rows[i].as_object_mut() {
            row.retain(|key, _| SHORT.contains(&key.as_str()) || key == "snoozedHours");
            row.insert("cut".into(), json!(true));
        }
        total -= before.saturating_sub(size(&rows[i]));
    }
}

impl TaskLists {
    pub(in super::super) fn list(&self, space: &str) -> Option<&task_list::TaskList> {
        self.spaces.get(space).map(|s| &s.list)
    }

    pub(in super::super) fn loaded(
        &self,
        space: &str,
        path: &Path,
    ) -> Option<&task_list::TaskList> {
        self.spaces
            .get(space)
            .filter(|s| s.path == path)
            .map(|s| &s.list)
    }

    pub(in super::super) fn peek(
        &self,
        space: &str,
        path: &Path,
    ) -> Result<std::borrow::Cow<'_, [ListTask]>, String> {
        Ok(match self.loaded(space, path) {
            Some(list) => list.tasks.as_slice().into(),
            // The loader sets a corrupt file aside. A bot read must never write.
            None => task_list::peek(path)
                .map_err(|_| "unavailable")?
                .tasks
                .into(),
        })
    }

    pub(in super::super) fn bot_tasks(
        &self,
        space: &str,
        path: &Path,
        attempts: &Attempts,
        redact: &impl Fn(&str) -> String,
        project: impl Fn(&mut Value),
    ) -> Result<Value, String> {
        let tasks = self.peek(space, path)?;
        let row = |task| {
            let mut row = attempts.filtered(task, redact);
            // Its report goes to the worker that split it off, so that one acts next.
            let leader = super::delegation::parts::leads(attempts.live, &tasks, task);
            if let Some(run) = leader.and_then(|id| attempts.live.get(&id)) {
                row["reportsTo"] = json!(run.name);
                if row["next"] == "coordinator" {
                    row["next"] = json!("worker");
                }
            }
            project(&mut row);
            row
        };
        let mut rows: Vec<_> = tasks.iter().map(row).collect();
        fit(&mut rows, MAX_ROWS_BYTES);
        Ok(json!({"tasks":rows}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn past(run: &str, state: &str, report: Option<&str>) -> Task {
        let mut live = crate::modules::workspace_state::worker_host::tests::live("s");
        live.report = report.map(str::to_owned);
        Task::finished(run, &live, state, 70)
    }

    fn list(runs: &[&str]) -> TaskList {
        let mut list = TaskList::new();
        let id = task_list::create(&mut list, "Push", "", 1).unwrap().id;
        for run in runs {
            let event = WorkerEvent::Started {
                run: (*run).to_owned(),
            };
            task_list::worker_event(&mut list, id, event, true, 2).unwrap();
        }
        list
    }

    fn row(list: &TaskList, live: &HashMap<String, Live>, finished: &[Task]) -> Value {
        let attempts = Attempts {
            seen: live
                .iter()
                .filter(|(_, r)| r.space == "s" && !r.hidden)
                .map(|(id, r)| (id.as_str(), r))
                .collect(),
            live,
            finished,
        };
        attempts.describe(&list.tasks[0])
    }

    #[test]
    fn an_empty_roster_still_shows_the_saved_report_of_the_newest_attempt() {
        let mut list = list(&["old", "new"]);
        let done = WorkerEvent::ReportedDone { run: "new".into() };
        task_list::worker_event(&mut list, 1, done, true, 3).unwrap();
        let finished = [
            past("old", "failed", Some("first try")),
            past("new", "unknown", Some("pushed")),
        ];
        let row = row(&list, &HashMap::new(), &finished);
        assert_eq!(row["attempt"]["runId"], "new");
        assert_eq!(row["attempt"]["report"], "pushed");
        assert_eq!(row["attempt"]["at"], 70);
        assert_eq!(row["attempt"]["older"], 1);
        assert_eq!(row["attempt"]["state"], "unknown");
        assert_eq!(row["missing"], "check_against_done_means");
        assert_eq!(row["next"], "coordinator");
        // The worker's claim is not a verdict.
        assert_eq!(row["verdict"], "unknown");
    }

    #[test]
    fn absent_evidence_is_unknown_and_long_evidence_is_marked_cut() {
        let list = list(&["new"]);
        let gone = row(&list, &HashMap::new(), &[past("other", "done", Some("no"))]);
        for field in ["state", "at", "report"] {
            assert_eq!(gone["attempt"][field], "unknown", "{field}");
        }
        assert_eq!(gone["missing"], "result");
        let long = "x".repeat(900);
        let cut = row(&list, &HashMap::new(), &[past("new", "done", Some(&long))]);
        assert_eq!(cut["attempt"]["reportCut"], true);
        let shown = cut["attempt"]["report"].as_str().unwrap();
        assert_eq!(shown.chars().count(), MAX_REPORT);
    }

    #[test]
    fn recall_hides_a_phrase_across_the_report_cut_before_shortening() {
        let list = list(&["new"]);
        let text = format!("{} violet272 map", "x".repeat(MAX_REPORT - 11));
        let finished = [past("new", "done", Some(&text))];
        let attempts = Attempts {
            seen: HashMap::new(),
            live: &HashMap::new(),
            finished: &finished,
        };
        let original = attempts.describe(&list.tasks[0]);
        assert!(original["attempt"]["report"]
            .as_str()
            .unwrap()
            .contains("violet272"));
        let row = attempts.filtered(&list.tasks[0], &|s| s.replace("violet272 map", "…"));
        assert!(!row.to_string().contains("violet272"));
        assert_eq!(finished[0].report.as_deref(), Some(text.as_str()));
    }

    #[test]
    fn the_report_of_a_worker_that_is_gone_stays_readable_in_full() {
        // The worker reported, a follow-up of the same name was lost in a restart.
        let list = list(&["told", "lost"]);
        let long = "x".repeat(900);
        let mut finished = [
            past("told", "done", Some(&long)),
            past("lost", "unknown", None),
        ];
        finished[1].ended_at += 1;
        let live = HashMap::new();
        let attempts = Attempts {
            seen: HashMap::new(),
            live: &live,
            finished: &finished,
        };
        let row = attempts.describe(&list.tasks[0]);
        assert_eq!(row["attempt"]["runId"], "lost");
        assert_eq!(row["attempt"]["lastReport"]["runId"], "told");
        assert_eq!(row["attempt"]["lastReport"]["reportCut"], true);
        let status = attempts.ended(&list.tasks, "tab").unwrap();
        assert_eq!(status["report"], long.as_str());
        assert_eq!(
            (&status["task"], &status["ended"]),
            (&json!(1), &json!(true))
        );
        assert_eq!(status["later"]["status"], "unknown");
        assert!(attempts.ended(&list.tasks, "nobody").is_none());
        // A worker taken over by a person is live but hidden, and stays so.
        let run = crate::modules::workspace_state::worker_host::tests::live("s");
        let live = HashMap::from([("told".to_owned(), run)]);
        let attempts = Attempts {
            live: &live,
            ..attempts
        };
        assert!(attempts.ended(&list.tasks, "tab").unwrap()["report"].is_null());
        assert!(attempts.describe(&list.tasks[0])["attempt"]["lastReport"].is_null());
    }

    #[test]
    fn a_run_the_coordinator_may_not_see_shows_nothing() {
        let list = list(&["new"]);
        for hide in [
            (|r: &mut Live| r.space = "x".into()) as fn(&mut Live),
            |r| r.hidden = true,
        ] {
            let mut run = crate::modules::workspace_state::worker_host::tests::live("s");
            run.report = Some("secret".into());
            hide(&mut run);
            let live = HashMap::from([("new".to_owned(), run)]);
            let row = row(&list, &live, &[past("new", "done", Some("secret"))]);
            assert!(!row.to_string().contains("secret"));
            assert_eq!(row["attempt"]["state"], "unknown");
        }
    }

    #[test]
    fn a_long_list_keeps_the_text_of_the_newest_tasks() {
        let one = |at: u64| json!({"updatedAt":at,"note":"n".repeat(90),"attempt":{"report":"r"}});
        let mut rows = [one(3), one(1), one(2)];
        let max = rows.iter().map(|r| r.to_string().len() + 1).sum::<usize>() - 60;
        fit(&mut rows, max);
        assert!(rows[1]["note"].is_null() && rows[1]["attempt"]["reportCut"] == true);
        assert!(rows[0]["note"].is_string() && rows[2]["note"].is_string());
    }

    #[test]
    fn a_full_list_still_fits_a_private_message() {
        let text = "x".repeat(240);
        let mut list = list(&["new"]);
        let mut task = list.tasks.remove(0);
        (task.title, task.note, task.done_means) = (text[..80].into(), text.clone(), Some(text));
        let count = (task_list::MAX_OPEN + task_list::MAX_CLOSED) as u32;
        list.tasks.extend((1..=count).map(|n| {
            let mut next = task.clone();
            (next.id, next.updated_at) = (n, u64::from(n));
            next
        }));
        let empty = HashMap::new();
        let attempts = Attempts {
            seen: HashMap::new(),
            live: &empty,
            finished: &[],
        };
        let mut rows: Vec<_> = list.tasks.iter().map(|t| attempts.describe(t)).collect();
        fit(&mut rows, MAX_ROWS_BYTES);
        assert!(json!({"tasks":rows}).to_string().len() < 56 * 1024);
        assert_eq!(rows.len() as u32, count);
        assert!(rows[0]["cut"] == true && SHORT.iter().all(|key| !rows[0][key].is_null()));
        assert!(rows[count as usize - 1]["doneMeans"].is_string());
    }

    #[test]
    fn the_next_actor_follows_the_open_step() {
        let mut list = list(&["new"]);
        let run = crate::modules::workspace_state::worker_host::tests::live("s");
        let live = HashMap::from([("new".to_owned(), run)]);
        assert_eq!(row(&list, &live, &[])["next"], "worker");
        list.tasks[0].proposed = true;
        assert_eq!(row(&list, &live, &[])["next"], "owner");
        list.tasks[0].proposed = false;
        list.tasks[0].status = Status::NeedsYou;
        assert_eq!(row(&list, &live, &[])["next"], "owner");
        list.tasks[0].status = Status::Done;
        let closed = row(&list, &live, &[]);
        assert!(closed["next"].is_null() && closed["missing"].is_null());
    }
}
