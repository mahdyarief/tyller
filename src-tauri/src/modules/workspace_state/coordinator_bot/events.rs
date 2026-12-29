//! Capture events under the worker lock and persist them after releasing it.
use super::super::task_list::Task;
use super::*;
use journal::{Durability, Journal};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

#[derive(Default)]
pub(crate) struct Inbox {
    tasks: HashMap<u32, u64>,
    /// Seen open in this process, so an old closed task writes nothing.
    open: HashSet<u32>,
    pending: Vec<ChatItem>,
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
        for task in tasks {
            if !task.status.is_closed() {
                self.open.insert(task.id);
                continue;
            }
            let asked = task.decision.as_ref();
            let declined = asked.is_some_and(|d| d.next.is_some() && d.closed);
            if !self.open.remove(&task.id) || task.status.as_str() != "done" || declined {
                continue;
            }
            let follows = |t: &&Task| {
                let from = t.decision.as_ref().and_then(|d| d.next);
                t.pending() && from == Some(task.id)
            };
            self.pending.push(ChatItem::Closed(Closure {
                task: task.id,
                revision: task.revision,
                title: task.title.clone(),
                result: task.note.clone(),
                links: task.links.clone(),
                verdict: None,
                follow_up: tasks.iter().find(follows).map(|t| ClosureLink {
                    space: space.into(),
                    task: t.id,
                }),
            }));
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
        if self.pending.is_empty() {
            return None;
        }
        Some(Batch {
            workspace: workspace.into(),
            space: space.clone(),
            activation: *activation,
            items: std::mem::take(&mut self.pending),
        })
    }
}
pub(crate) struct Batch {
    workspace: PathBuf,
    space: SpaceKey,
    activation: u64,
    items: Vec<ChatItem>,
}
impl Batch {
    #[cfg(all(test, target_os = "linux"))]
    pub(crate) fn test_items(&self) -> &[ChatItem] {
        &self.items
    }

    pub(in super::super) fn append(&self, j: &mut dyn Journal) -> Result<ChatChanged, String> {
        let engine = j.metadata(self.activation)?.0;
        for item in &self.items {
            j.append(
                ChatRecord {
                    version: 1,
                    seq: 0,
                    timestamp_ms: 0,
                    revision: 0,
                    turn: None,
                    request: None,
                    source: "worker".into(),
                    engine,
                    model: None,
                    item: item.clone(),
                },
                Durability::Sync,
            )?;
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
