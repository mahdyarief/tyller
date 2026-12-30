//! What build 0e0ce187 can read of the files that this one writes: an installer
//! goes back to an older build when a new one fails.

use super::*;
use serde::Deserialize;

/// The shape of a run in 0e0ce187, which takes no other field.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[allow(dead_code)]
struct OldRun {
    pane: Option<(u32, u32, u32)>,
    task_id: String,
    checkout: Option<Value>,
    retry_of: Option<String>,
    title: String,
    tab_name: String,
    provider: String,
    model: Option<String>,
    account: Option<String>,
    role: Option<String>,
    state: String,
    report: Option<String>,
    artifact: Option<String>,
    started_at: u64,
    ended_at: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OldRuns {
    tasks: Vec<OldRun>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum OldKind {
    Created,
    Status,
    Note,
    Criteria,
    Worker,
    Report,
    Question,
    Answer,
    Comment,
    Reply,
    Links,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum OldStatus {
    Planned,
    InProgress,
    Waiting,
    NeedsYou,
    Done,
    Canceled,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum OldBy {
    Agent,
    #[serde(alias = "terax")]
    Tyller,
    Person,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct OldEntry {
    id: u32,
    at: u64,
    by: OldBy,
    kind: OldKind,
    #[serde(default)]
    text: String,
    status: Option<OldStatus>,
    run: Option<String>,
    worker: Option<String>,
    outcome: Option<String>,
    key: Option<String>,
    images: Option<u32>,
}

#[derive(Deserialize)]
#[allow(dead_code)]
struct OldDecision {
    revision: u64,
    question: String,
    choices: Vec<String>,
    recommended: Option<String>,
    confirm: bool,
    answer: Option<String>,
    #[serde(default)]
    closed: bool,
    next: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct OldTask {
    id: u32,
    title: String,
    status: OldStatus,
    #[serde(default)]
    note: String,
    done_means: Option<String>,
    #[serde(default)]
    runs: Vec<String>,
    set_by: OldBy,
    revision: u64,
    person_revision: u64,
    created_at: u64,
    updated_at: u64,
    reported_run: Option<String>,
    #[serde(default)]
    proposed: bool,
    parent_task: Option<u32>,
    #[serde(default)]
    by_worker: bool,
    decision: Option<OldDecision>,
    #[serde(default)]
    checked: bool,
    #[serde(default)]
    links: Vec<String>,
    branch: Option<String>,
    #[serde(default)]
    history: Vec<OldEntry>,
    snoozed: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
#[allow(dead_code)]
struct OldList {
    next_id: u32,
    tasks: Vec<OldTask>,
    #[serde(default)]
    forgotten: Vec<String>,
    #[serde(default)]
    cleanup: Value,
}

impl Desk {
    fn tell(&mut self, run: &str) {
        self.run().report_state = None;
        let told = self.host.tell(run, "m1", "Use CSV", (None, None), None);
        told.unwrap();
    }

    fn bytes(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.dir.path().join(name)).unwrap()
    }
}

#[test]
fn an_older_build_reads_the_runs_and_the_tasks() {
    let mut desk = Desk::new();
    let run = desk.runs[0].clone();
    desk.tell(&run);
    desk.run().set_report_state("finished", None, Some("done"));
    let ended = desk.runs[1].clone();
    desk.host.leave(&ended, None);
    desk.look(0);
    assert!(desk.host.tasks.tabs.by_run.contains_key(&ended));
    let side = String::from_utf8(desk.bytes("tasks.tabs.json")).unwrap();
    assert!(side.contains("pane_"), "{side}");

    let runs: OldRuns = serde_json::from_slice(&desk.bytes("tasks.json")).unwrap();
    assert_eq!(runs.tasks.len(), 2);
    assert!(runs
        .tasks
        .iter()
        .all(|r| r.report.as_deref() == Some("finished")));
    let list: OldList = serde_json::from_slice(&desk.bytes("list.json")).unwrap();
    let mut entries = list.tasks.iter().flat_map(|t| &t.history);
    assert!(entries.any(|e| e.text == "Use CSV"));
}

/// Kinds, plans, phases and summaries are new since then.
#[test]
fn an_older_build_reads_tasks_with_phases_and_this_one_goes_on_after_it() {
    use task_list::flow;
    let mut desk = Desk::new();
    let (id, run) = (desk.tasks[0], desk.runs[0].clone());
    let args = json!({"kind":"feature",
        "plan":{"goal":"Export as CSV","verify":"Open it","approved":true,
            "parts":[{"work":"Write it","worker":"oak","files":"src"}]},
        "summary":{"done":"It works","parts":["Written"],"files":["a.rs"],
            "passed":4,"total":4,"unchecked":"A large file"}});
    desk.host.tasklists.edit(&desk.space, |list| {
        let task = list.tasks.iter_mut().find(|t| t.id == id).unwrap();
        task.flow = flow::merge(task, &json!({"kind":"feature","plan":args["plan"]})).unwrap();
        task.flow = flow::merge(task, &args).unwrap();
        flow::begin(list, id, &run, "oak", Some(flow::Phase::Execute));
        let revision = list.task(id).unwrap().revision;
        let question = Change {
            status: Some(Status::NeedsYou),
            note: Some("Which one?".into()),
            ..Default::default()
        };
        task_list::agent_update(list, id, revision, question, Default::default(), 9).unwrap();
        let task = list.tasks.iter_mut().find(|t| t.id == id).unwrap();
        task.flow = flow::merge(task, &args).unwrap();
    });
    desk.save();
    let text = String::from_utf8(desk.bytes("list.json")).unwrap();
    for field in ["kindsFrom", "\"flow\"", "summary", "jobs", "risky"] {
        assert_eq!(text.contains(field), field != "risky", "{field}");
    }
    let old: OldList = serde_json::from_str(&text).unwrap();
    assert_eq!(old.tasks.len(), 2);

    // It writes only what it knows. The task then goes on as one from before.
    let mut list: Value = serde_json::from_str(&text).unwrap();
    list.as_object_mut().unwrap().remove("kindsFrom");
    for task in list["tasks"].as_array_mut().unwrap() {
        task.as_object_mut().unwrap().remove("flow");
    }
    std::fs::write(desk.dir.path().join("list.json"), list.to_string()).unwrap();
    desk.load();
    let list = desk.host.tasklists.list(&desk.space).unwrap();
    assert!(list.task(id).unwrap().flow.is_none());
    flow::may_start(list, id, "ash", None, false).unwrap();
}

/// Two builds saved both in a way that 0e0ce187 cannot read.
#[test]
fn files_that_an_older_build_cannot_read_are_written_again_at_once() {
    let mut desk = Desk::new();
    let run = desk.runs[0].clone();
    desk.tell(&run);
    desk.run().set_report_state("finished", None, Some("done"));
    desk.host.leave(&run, None);
    desk.look(0);
    let pane = desk.host.tasks.tabs.by_run[&run].pane.clone();
    let write = |name: &str, value: &Value| {
        std::fs::write(desk.dir.path().join(name), value.to_string()).unwrap();
    };
    let mut runs: Value = serde_json::from_slice(&desk.bytes("tasks.json")).unwrap();
    runs["tabs"] = json!({ run.as_str(): pane });
    write("tasks.json", &runs);
    let list = String::from_utf8(desk.bytes("list.json")).unwrap();
    let list = list.replace("\"kind\":\"note\"", "\"kind\":\"message\"");
    assert!(list.contains("\"kind\":\"message\""));
    std::fs::write(desk.dir.path().join("list.json"), list).unwrap();
    std::fs::remove_file(desk.dir.path().join("tasks.tabs.json")).unwrap();
    assert!(serde_json::from_slice::<OldRuns>(&desk.bytes("tasks.json")).is_err());
    assert!(serde_json::from_slice::<OldList>(&desk.bytes("list.json")).is_err());

    desk.load();
    desk.save();
    serde_json::from_slice::<OldRuns>(&desk.bytes("tasks.json")).unwrap();
    serde_json::from_slice::<OldList>(&desk.bytes("list.json")).unwrap();
    let task = desk
        .host
        .tasklists
        .task(&desk.space, desk.tasks[0])
        .unwrap();
    assert!(task.history.iter().any(|e| e.told() && e.text == "Use CSV"));
    assert_eq!(desk.host.tasks.tabs.by_run[&run].pane, pane);
    desk.load();
    assert_eq!(desk.host.tasks.tabs.by_run[&run].pane, pane);
}

#[test]
fn a_tab_stays_when_an_older_build_ran_meanwhile() {
    let mut desk = Desk::new();
    let run = desk.runs[0].clone();
    desk.host.leave(&run, None);
    desk.look(0);
    desk.load();
    assert!(desk.host.tasks.tabs.by_run.contains_key(&run));
    // It writes the runs and leaves the file beside them alone.
    let mut runs: Value = serde_json::from_slice(&desk.bytes("tasks.json")).unwrap();
    runs["tasks"][0]["endedAt"] = json!(clock() + 1);
    std::fs::write(desk.dir.path().join("tasks.json"), runs.to_string()).unwrap();
    desk.load();
    assert!(desk.host.tasks.tabs.by_run.is_empty());
}
