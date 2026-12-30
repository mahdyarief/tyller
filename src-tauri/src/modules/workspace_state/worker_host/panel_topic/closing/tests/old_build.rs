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
struct OldEntry {
    #[allow(dead_code)]
    kind: OldKind,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct OldTask {
    #[serde(default)]
    history: Vec<OldEntry>,
}

#[derive(Deserialize)]
struct OldList {
    tasks: Vec<OldTask>,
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
