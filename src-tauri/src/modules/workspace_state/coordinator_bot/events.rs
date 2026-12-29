//! Capture events under the worker lock and persist them after releasing it.
use super::super::task_list::Task;
use super::*;
use journal::{Durability, Journal};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

/// The source of a result whose entry a crash prevented.
pub(super) const MISSED: &str = "restart";

#[derive(Default)]
pub(crate) struct Inbox {
    tasks: HashMap<u32, u64>,
    /// Seen open in this process, so an old closed task writes nothing.
    open: HashSet<u32>,
    pending: Vec<ChatItem>,
    started: bool,
    /// Done before this start, with the time. The journal keeps only what it missed.
    late: Vec<(u64, ChatItem)>,
}
impl Inbox {
    pub(crate) fn track(&mut self, id: u32) {
        self.tasks.entry(id).or_insert(u64::MAX);
    }
    pub(crate) fn changed(&mut self, id: u32, revision: u64, status: &str, title: &str) {
        let Some(previous) = self.tasks.get_mut(&id) else {
            return;
        };
        if *previous == revision {
            return;
        }
        *previous = revision;
        self.push("", Some(id), format!("{title} · {status}"));
    }
    /// One entry when an open task is done. A second confirmation finds it closed.
    /// A declined next step had no result, so it leaves none.
    pub(crate) fn closed(&mut self, space: &str, tasks: &[Task]) {
        let first = !std::mem::replace(&mut self.started, true);
        for task in tasks {
            if !task.status.is_closed() {
                self.open.insert(task.id);
                continue;
            }
            let asked = task.decision.as_ref();
            let declined = asked.is_some_and(|d| d.next.is_some() && d.closed);
            let seen = self.open.remove(&task.id);
            if !(seen || first) || task.status.as_str() != "done" || declined {
                continue;
            }
            let follows = |t: &&Task| {
                let from = t.decision.as_ref().and_then(|d| d.next);
                t.pending() && from == Some(task.id)
            };
            let entry = ChatItem::Closed(Closure {
                task: task.id,
                revision: task.revision,
                title: task.title.clone(),
                result: task.note.clone(),
                links: task.links.clone(),
                verdict: task.verdict().map(Into::into),
                report: task.reported_run.clone(),
                decision: asked.and_then(|d| {
                    let text = format!("{} {}", d.question, d.answer.as_ref()?);
                    let text = ChatItem::redact_answer(&text);
                    Some(text[..text.floor_char_boundary(2048)].to_owned())
                }),
                follow_up: tasks.iter().find(follows).map(|t| ClosureLink {
                    space: space.into(),
                    task: t.id,
                }),
            });
            if seen {
                self.pending.push(entry);
            } else {
                self.late.push((task.updated_at, entry));
            }
        }
    }
    pub(crate) fn push(&mut self, run: &str, task: Option<u32>, mut summary: String) {
        if let Some(id) = task {
            self.track(id)
        }
        let mut limit = TOOL_BYTES.min(summary.len());
        while !summary.is_char_boundary(limit) {
            limit -= 1
        }
        summary.truncate(limit);
        self.pending.push(ChatItem::Worker {
            run: run.into(),
            task: task.map(|n| n.to_string()),
            summary,
        });
    }
    pub(crate) fn take(&mut self, workspace: &Path, owner: &Owner) -> Option<Batch> {
        let Owner::Bot(space, activation) = owner else {
            return None;
        };
        if self.pending.is_empty() && self.late.is_empty() {
            return None;
        }
        Some(Batch {
            workspace: workspace.into(),
            space: space.clone(),
            activation: *activation,
            items: std::mem::take(&mut self.pending),
            late: std::mem::take(&mut self.late),
        })
    }
}
pub(crate) struct Batch {
    workspace: PathBuf,
    space: SpaceKey,
    activation: u64,
    items: Vec<ChatItem>,
    late: Vec<(u64, ChatItem)>,
}
impl Batch {
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn test_items(&self) -> &[ChatItem] {
        &self.items
    }

    pub(in super::super) fn append(&self, j: &mut dyn Journal) -> Result<ChatChanged, String> {
        let engine = j.metadata(self.activation)?.0;
        let late = self.late.iter().map(|(at, item)| (*at, MISSED, item));
        let new = self.items.iter().map(|item| (0, "worker", item));
        for (at, source, item) in late.chain(new) {
            let saved = j.append(
                ChatRecord {
                    version: 1,
                    seq: 0,
                    timestamp_ms: at,
                    revision: 0,
                    turn: None,
                    request: None,
                    source: source.into(),
                    engine,
                    model: None,
                    item: item.clone(),
                },
                Durability::Sync,
            );
            // The journal refuses a result that it already has.
            if source != MISSED || saved.as_ref().is_err_and(|e| e != "invalid_record") {
                saved?;
            }
        }
        Ok(j.metadata(self.activation)?.1)
    }
    pub(crate) fn deliver(self, app: &AppHandle) {
        let result =
            journal::open(&self.workspace, &self.space).and_then(|mut j| self.append(&mut *j));
        match result {
            Ok(change) => publish(app, &self.space, &change),
            Err(_) => eprintln!("Could not persist coordinator worker events"),
        }
    }
}

#[test]
fn a_task_leaves_one_entry_when_it_is_done() {
    use super::super::task_list::Status;
    let mut task: Task = serde_json::from_value(serde_json::json!({
        "id": 5, "title": "Export", "status": "done", "note": "4 files", "revision": 3,
        "setBy": "agent", "personRevision": 0, "createdAt": 1, "updatedAt": 1, "links": ["1234567"],
    }))
    .unwrap();
    let mut inbox = Inbox::default();
    inbox.closed("s", std::slice::from_ref(&task));
    assert!(inbox.pending.is_empty(), "closed before this start");
    let mut step = |task: &mut Task, status, revision| {
        (task.status, task.revision) = (status, revision);
        inbox.closed("s", std::slice::from_ref(task));
        inbox.closed("s", std::slice::from_ref(task));
        inbox.pending.len()
    };
    assert_eq!(step(&mut task, Status::NeedsYou, 4), 0);
    assert_eq!(step(&mut task, Status::Done, 5), 1);
    assert_eq!(step(&mut task, Status::InProgress, 6), 1);
    assert_eq!(
        step(&mut task, Status::Canceled, 7),
        1,
        "nothing was accepted"
    );
    assert_eq!(step(&mut task, Status::Waiting, 8), 1);
    assert_eq!(step(&mut task, Status::Done, 9), 2);
    let ChatItem::Closed(entry) = &inbox.pending[0] else {
        panic!()
    };
    assert_eq!((entry.revision, &entry.result[..]), (5, "4 files"));
    assert_eq!(entry.links, ["1234567"]);
}

/// A verified task closes itself and offers the next step in one write.
#[test]
fn a_self_closed_task_links_its_open_decision_and_a_declined_one_adds_nothing() {
    use super::super::task_list::{self, Change, Status, TaskList};
    let mut list = TaskList::new();
    let mut inbox = Inbox::default();
    let first = task_list::create(&mut list, "Audit", "", 1).unwrap();
    inbox.closed("s", &list.tasks);
    let mut change = Change {
        status: Some(Status::Done),
        note: Some("3 findings".into()),
        ..Default::default()
    };
    let args = serde_json::json!({"nextSteps":["Fix totals"],"why":"They differ"});
    change.coordinator(&first, &args).unwrap();
    let worker = Default::default();
    task_list::agent_update(&mut list, first.id, first.revision, change, worker, 2).unwrap();
    inbox.closed("s", &list.tasks);
    inbox.closed("s", &list.tasks);
    let asked = list.tasks.iter().find(|t| t.pending()).unwrap().clone();
    let [ChatItem::Closed(entry)] = &inbox.pending[..] else {
        panic!("one entry")
    };
    assert_eq!((entry.task, &entry.result[..]), (first.id, "3 findings"));
    assert_eq!(entry.follow_up.as_ref().unwrap().task, asked.id);

    // Stopping there is a decision, not a result.
    let mut stopped = list.clone();
    task_list::answer(&mut stopped, asked.id, asked.revision, "", true, 3).unwrap();
    inbox.closed("s", &stopped.tasks);
    assert_eq!(inbox.pending.len(), 1);

    // A picked step is work with its own result, and its own entry.
    task_list::answer(&mut list, asked.id, asked.revision, "Fix totals", false, 3).unwrap();
    inbox.closed("s", &list.tasks);
    let work = list.task(asked.id).unwrap().clone();
    let mut change = Change {
        status: Some(Status::Done),
        note: Some("Totals match".into()),
        ..Default::default()
    };
    change.coordinator(&work, &serde_json::json!({})).unwrap();
    let worker = Default::default();
    task_list::agent_update(&mut list, work.id, work.revision, change, worker, 4).unwrap();
    inbox.closed("s", &list.tasks);
    let Some(ChatItem::Closed(entry)) = inbox.pending.last() else {
        panic!()
    };
    assert_eq!((inbox.pending.len(), entry.task), (2, work.id));
    assert!(entry.follow_up.is_none());
}

#[test]
fn offline_reports_and_changes_replay_without_a_turn() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    let space = SpaceKey {
        id: "s".into(),
        root: "/synthetic".into(),
    };
    let owner = Owner::Bot(space.clone(), 1);
    let mut inbox = Inbox::default();
    inbox.push("r", Some(5), "question · ready?".into());
    inbox.changed(5, 1, "waiting", "Test");
    inbox.changed(5, 1, "waiting", "Test");
    inbox.push("r", Some(5), "報".repeat(TOOL_BYTES));
    inbox.push("r", Some(5), "exited".into());
    let batch = inbox.take(&path, &owner).unwrap();
    assert!(inbox.take(&path, &owner).is_none());
    batch
        .append(&mut *journal::open(&path, &space).unwrap())
        .unwrap();
    let mut j = journal::open(&path, &space).unwrap();
    let recovery = j.recover().unwrap();
    assert!(!recovery.read_only && recovery.queued.is_empty());
    let page = j.page(None).unwrap();
    assert_eq!(page.records.len(), 4);
    assert!(page.records.iter().all(|r| r.turn.is_none()
        && matches!(&r.item,ChatItem::Worker{summary,..} if summary.len()<=TOOL_BYTES)));
    let mut invalid = page.records[0].clone();
    invalid.item = ChatItem::Tool {
        name: "x".into(),
        allowed: true,
        summary: "x".into(),
    };
    assert!(j.append(invalid, Durability::Sync).is_err());
}

/// The app ended between the closing and its entry. The next start writes it once.
#[test]
fn an_interrupted_close_leaves_one_result_one_question_and_starts_nothing() {
    use super::super::task_list::{self, Change, Status, TaskList, WorkerEvent};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("workspace.json");
    let space = SpaceKey {
        id: "s".into(),
        root: "/synthetic".into(),
    };
    let owner = Owner::Bot(space.clone(), 1);
    let later = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
        + 60_000;
    let close = |list: &mut TaskList, title: &str, args: serde_json::Value, at| {
        let id = task_list::create(list, title, "", at).unwrap().id;
        let run = || "r1".to_owned();
        for event in [
            WorkerEvent::Started { run: run() },
            WorkerEvent::ReportedDone { run: run() },
        ] {
            task_list::worker_event(list, id, event, true, at).unwrap();
        }
        let task = list.task(id).unwrap().clone();
        let mut change = Change {
            status: Some(Status::Done),
            note: Some(format!("{title}: 2 rows differ")),
            ..Default::default()
        };
        change.coordinator(&task, &args).unwrap();
        let worker = Default::default();
        task_list::agent_update(list, id, task.revision, change, worker, at).unwrap();
        id
    };
    let start = |list: &TaskList| {
        let mut inbox = Inbox::default();
        inbox.closed("s", &list.tasks);
        if let Some(batch) = inbox.take(&path, &owner) {
            batch
                .append(&mut *journal::open(&path, &space).unwrap())
                .unwrap();
        }
        let page = journal::open(&path, &space).unwrap().page(None).unwrap();
        let entries = page.records.into_iter().filter_map(|r| match r.item {
            ChatItem::Closed(entry) => Some(entry),
            _ => None,
        });
        entries.collect::<Vec<_>>()
    };
    let mut list = TaskList::new();
    // From before Tyller kept entries, so nothing is filled in.
    close(&mut list, "Old work", serde_json::json!({}), 1);
    assert!(start(&list).is_empty());
    let mut inbox = Inbox::default();
    let known = task_list::create(&mut list, "Known", "", 2).unwrap();
    inbox.closed("s", &list.tasks);
    task_list::person_update(
        &mut list,
        known.id,
        known.revision,
        Change {
            status: Some(Status::Done),
            ..Default::default()
        },
        3,
    )
    .unwrap();
    inbox.closed("s", &list.tasks);
    let batch = inbox.take(&path, &owner).unwrap();
    batch
        .append(&mut *journal::open(&path, &space).unwrap())
        .unwrap();

    let next = serde_json::json!({"nextSteps":["Reconcile the totals"],"why":"They differ"});
    let audit = close(&mut list, "Audit", next, later);
    for _ in 0..2 {
        let entries = start(&list);
        assert_eq!(entries.len(), 2, "one entry however often it starts");
        let entry = entries.iter().find(|e| e.task == audit).unwrap();
        assert_eq!(entry.verdict.as_deref(), Some("checked"));
        assert_eq!(entry.report.as_deref(), Some("r1"));
        let asked = task_list::next_after(&list.tasks, audit).unwrap();
        assert_eq!(entry.follow_up.as_ref().unwrap().task, asked);
    }
    let j = journal::open(&path, &space).unwrap();
    let ChatReply::Search { hits, .. } = j.search("audit", None).unwrap() else {
        panic!()
    };
    assert_eq!(hits.len(), 1);
    assert_eq!(list.tasks.iter().filter(|t| t.pending()).count(), 1);
    // Stopping there closes the question and starts nothing.
    let asked = task_list::next_after(&list.tasks, audit).unwrap();
    let revision = list.task(asked).unwrap().revision;
    task_list::answer(&mut list, asked, revision, "", true, later).unwrap();
    let stopped = list.task(asked).unwrap();
    assert!(stopped.status.is_closed() && stopped.runs.is_empty());
    assert_eq!(start(&list).len(), 2);
}
