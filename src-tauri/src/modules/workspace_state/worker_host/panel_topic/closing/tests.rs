use super::super::tests::bound_workers;
use super::*;
use std::sync::Mutex;
use task_list::{Change, Status};
use tyller_state::workspace::{persistence, PaneNode};

const OWNER: Owner = Owner::Terminal(9);

/// Two workers of a Coordinator, each with a report on a task of its own.
struct Desk {
    host: Workers,
    model: Workspace,
    space: String,
    runs: [String; 2],
    tasks: [u32; 2],
    terminals: Fake,
    saving: bool,
    dir: tempfile::TempDir,
}

#[derive(Default)]
struct Fake {
    stopped: Vec<u32>,
    typed: bool,
    output: u64,
}

impl Terminals for Fake {
    fn look(&self, _: &mut Live) {}
    fn rests(&self, _: &Live) -> u64 {
        0
    }
    fn typed(&self, _: u32) -> bool {
        self.typed
    }
    fn output(&self, _: u32, _: u32) -> u64 {
        self.output
    }
    fn stop(&mut self, pty: u32) -> Result<(), String> {
        self.stopped.push(pty);
        Ok(())
    }
}

impl Desk {
    fn new() -> Self {
        let (mut host, model, scope, runs) = bound_workers();
        let space = scope.space_id.clone();
        let dir = tempfile::tempdir().unwrap();
        host.tasks.ensure(&space, dir.path().join("tasks.json"));
        host.ensure_tasklist(&space, dir.path().join("list.json"));
        host.note(&space, 5, None, "", true, true).unwrap();
        let tasks = [0, 1].map(|i| {
            let id = &runs[i];
            let made = host.tasklists.run_task(&space, id);
            made.unwrap_or_else(|| {
                let lists = &mut host.tasklists;
                lists.start_run(&space, None, id, "Work", false, 1).unwrap()
            })
        });
        for run in host.live.values_mut() {
            run.coordinator = Some(OWNER);
            run.set_report_state("finished", None, Some("done"));
        }
        host.tasks.touch(&space);
        Self {
            host,
            model,
            space,
            runs,
            tasks,
            terminals: Fake::default(),
            saving: false,
            dir,
        }
    }

    fn run(&mut self) -> &mut Live {
        self.host.live.get_mut(&self.runs[0]).unwrap()
    }

    fn set(&mut self, task: u32, status: Status) {
        let revision = self
            .host
            .tasklists
            .task(&self.space, task)
            .unwrap()
            .revision;
        let change = Change {
            status: Some(status),
            ..Default::default()
        };
        let lists = &mut self.host.tasklists;
        lists
            .update_person(&self.space, task, revision, change, clock())
            .unwrap();
    }

    fn save(&mut self) {
        let host = Mutex::new(std::mem::take(&mut self.host));
        tasks::flush_tasks(&host);
        self.host = host.into_inner().unwrap();
    }

    /// Looks `after` ms from now; says whether the first worker's tab is open.
    fn look(&mut self, after: u64) -> (bool, Option<u64>) {
        let tab = self.host.live.get(&self.runs[0]).map(|r| r.tab);
        let tab = tab.or_else(|| {
            let mut ended = self.host.tasks.ended_tabs().iter();
            ended.find(|e| e.run == self.runs[0]).map(|e| e.tab)
        });
        let now = clock() + after;
        let boot = "boot";
        let again =
            self.host
                .end_finished(&self.model, boot, now, self.saving, &mut self.terminals);
        let closing = self.host.tasks.sweep_ended(&self.model);
        close_tabs(&mut self.model, closing);
        // As after every look in the app.
        self.save();
        let open = tab.is_some_and(|tab| self.model.space_for_tab(tab).is_some());
        (open, again)
    }

    /// Tyller starts again from its files, which give out new tab numbers.
    /// `kept`: the terminals went on without it.
    fn restart(&mut self, kept: bool) {
        self.look(0);
        self.save();
        let saved = persistence::save_workspace(&self.model).unwrap();
        self.model = persistence::load_workspace(&saved).unwrap();
        if !kept {
            let spaces = self.model.spaces_mut().iter_mut();
            for tab in spaces.flat_map(|s| &mut s.tabs) {
                if let TabKind::Terminal(terminal) = &mut tab.kind {
                    if let PaneNode::Leaf { pty_id, .. } = &mut terminal.tree {
                        *pty_id = None;
                    }
                }
            }
        }
        self.load();
    }

    fn load(&mut self) {
        self.host = Workers::default();
        self.terminals = Fake::default();
        let file = |name| self.dir.path().join(name);
        self.host.tasks.ensure(&self.space, file("tasks.json"));
        self.host.ensure_tasklist(&self.space, file("list.json"));
        self.host
            .note(&self.space, 5, None, "", true, true)
            .unwrap();
    }

    fn tabs(&self) -> usize {
        let mut spaces = self.model.spaces().iter();
        let space = spaces.find(|s| s.meta.id == self.space).unwrap();
        space.tabs.len()
    }

    /// The first task is closed and saved, and the time is over.
    fn settled(&mut self) -> bool {
        self.set(self.tasks[0], Status::Done);
        self.save();
        self.look(LATER).0
    }
}

#[test]
fn after_a_restart_the_tab_of_a_done_task_closes_too() {
    for kept in [true, false] {
        for (ended, first) in [(false, false), (true, false), (false, true)] {
            let mut desk = Desk::new();
            let run = desk.runs[0].clone();
            if ended {
                desk.host.leave(&run, None);
            }
            // Done before the restart, or only after it.
            if first {
                desk.set(desk.tasks[0], Status::Done);
            }
            desk.restart(kept);
            let tabs = desk.tabs();
            if !first {
                desk.look(LATER);
                assert_eq!(desk.tabs(), tabs, "its task is open");
                desk.set(desk.tasks[0], Status::Done);
                desk.save();
            }
            let (_, again) = desk.look(0);
            assert!(again.is_some() && desk.tabs() == tabs, "it waits here too");
            desk.look(LATER);
            assert_eq!(desk.tabs(), tabs - 1, "{kept} {ended} {first}");
            assert_eq!(desk.terminals.stopped.len(), usize::from(kept));
            desk.look(LATER);
            assert_eq!(desk.tabs(), tabs - 1, "the other worker's task is open");
            let finished = desk.host.tasks.finished(&desk.space);
            let own = finished.iter().find(|t| t.task_id == run).unwrap();
            assert_eq!(own.report.as_deref(), Some("finished"));
        }
    }
}

#[test]
fn after_a_restart_a_tab_that_is_not_only_the_workers_stays() {
    type Edit = fn(&mut Live);
    let before: [Edit; 5] = [
        |r| r.coordinator = None,
        |r| r.taken_over = true,
        |r| r.hands.typed_at = r.hands.reported_at + 1,
        |r| r.report_state = None,
        |r| r.hands.asks = true,
    ];
    for (case, edit) in before.into_iter().enumerate() {
        let mut desk = Desk::new();
        desk.look(0);
        edit(desk.run());
        desk.set(desk.tasks[0], Status::Done);
        desk.restart(true);
        let tabs = desk.tabs();
        desk.look(LATER);
        assert_eq!(desk.tabs(), tabs, "before the restart: {case}");
    }

    let ready = || {
        let mut desk = Desk::new();
        desk.set(desk.tasks[0], Status::Done);
        desk.restart(true);
        desk
    };
    let mut typed = ready();
    typed.terminals.typed = true;
    typed.look(0);
    typed.save();
    // Also when it starts once more.
    typed.restart(true);
    let mut works = ready();
    works.terminals.output = clock() + LATER;
    let mut saving = ready();
    saving.saving = true;
    let mut opened = ready();
    opened.set(opened.tasks[0], Status::Planned);
    opened.save();
    let mut unknown = ready();
    let (mut list, _) = unknown
        .host
        .tasklists
        .list_and_dirty(&unknown.space)
        .unwrap();
    list.tasks.retain(|t| t.id != unknown.tasks[0]);
    unknown.host.tasklists.restore(&unknown.space, list, false);
    let cases = [typed, works, saving, opened, unknown];
    for (case, mut desk) in cases.into_iter().enumerate() {
        let tabs = desk.tabs();
        desk.look(LATER);
        assert_eq!(desk.tabs(), tabs, "after the restart: {case}");
        assert!(desk.terminals.stopped.is_empty());
    }
}

mod old_build;

const LATER: u64 = QUIET_MS + 60_000;

#[test]
fn a_done_or_canceled_task_closes_its_worker_after_two_quiet_minutes() {
    for status in [Status::Done, Status::Canceled] {
        let mut desk = Desk::new();
        desk.save();
        assert_eq!(desk.look(LATER), (true, None), "a report closes nothing");
        desk.set(desk.tasks[0], status);
        desk.save();
        let (open, again) = desk.look(0);
        assert!(open && again.is_some_and(|at| at > clock()), "it waits");
        assert!(!desk.look(LATER).0, "{status:?}");
        assert_eq!(desk.terminals.stopped.len(), 1, "the other worker goes on");
        assert!(desk.host.live.contains_key(&desk.runs[1]));
        let finished = &desk.host.tasks.finished(&desk.space)[0];
        assert_eq!(finished.report.as_deref(), Some("finished"));
        assert_eq!(finished.state, "done");
        let task = desk.host.tasklists.task(&desk.space, desk.tasks[0]);
        assert_eq!(task.unwrap().status, status, "the exit changes no task");
    }
}

#[test]
fn a_worker_that_still_has_something_to_do_stays() {
    // Its turn began again, or it is asked for once more.
    let mut desk = Desk::new();
    desk.run().report_state = None;
    assert!(desk.settled(), "without a final report");
    let mut desk = Desk::new();
    desk.run().hands.asks = true;
    assert!(desk.settled(), "it waits for a permission");

    // It worked for a second task, which is open.
    let mut desk = Desk::new();
    let (space, run) = (desk.space.clone(), desk.runs[0].clone());
    let lists = &mut desk.host.tasklists;
    let second = lists
        .start_run(&space, None, &run, "More", false, 1)
        .unwrap();
    assert!(desk.settled(), "its other task is open");
    desk.set(second, Status::Done);
    desk.save();
    assert!(!desk.look(LATER).0);

    // A part of its task is open, or the task it is a part of.
    for (part, of) in [(1, 0), (0, 1)] {
        let mut desk = Desk::new();
        let ids = desk.tasks;
        let (low, high) = (ids[0].min(ids[1]), ids[0].max(ids[1]));
        // A parent always has the lower number.
        if (part, of) == (1, 0) && ids[0] != low || (part, of) == (0, 1) && ids[0] != high {
            desk.runs.swap(0, 1);
            desk.tasks.swap(0, 1);
        }
        let (part, of) = (desk.tasks[part], desk.tasks[of]);
        let lists = &mut desk.host.tasklists;
        lists.make_part(&desk.space, part, of).unwrap();
        assert!(desk.settled(), "{part} of {of} is open");
        desk.set(desk.tasks[1], Status::Done);
        desk.save();
        assert!(!desk.look(LATER).0, "now all of it is closed");
        assert_eq!(desk.terminals.stopped.len(), 2, "both at once");
    }

    let mut desk = Desk::new();
    let ticket = Ticket {
        space: desk.space.clone(),
        seats: vec![Some(desk.runs[0].clone())],
        ..super::super::super::tests::ticket()
    };
    desk.host.tickets.insert("next".into(), ticket);
    assert!(desk.settled(), "its next task is in a review");
    desk.host.tickets.clear();
    assert!(!desk.look(LATER).0);
}

#[test]
fn a_task_that_opens_again_keeps_its_worker() {
    let mut desk = Desk::new();
    desk.set(desk.tasks[0], Status::Done);
    desk.save();
    assert!(desk.look(0).0);
    desk.set(desk.tasks[0], Status::Planned);
    desk.save();
    assert_eq!(desk.look(LATER), (true, None));
}

#[test]
fn a_tab_that_a_person_opened_or_used_stays() {
    type Edit = fn(&mut Live);
    let cases: [(&str, Edit); 4] = [
        ("opened by the person", |r| r.coordinator = None),
        ("taken over", |r| r.taken_over = true),
        ("moved or private", |r| r.manual = true),
        // Also when what they sent was answered.
        ("typed after the report", |r| {
            r.hands.typed_at = r.hands.reported_at + 1;
        }),
    ];
    for (why, edit) in cases {
        let mut desk = Desk::new();
        edit(desk.run());
        assert!(desk.settled(), "{why}");
        assert!(
            desk.terminals.stopped.is_empty(),
            "{why}: its process goes on"
        );
        // Nor when the process ends by itself.
        let run = desk.runs[0].clone();
        desk.host.leave(&run, None);
        desk.save();
        assert!(desk.look(LATER).0, "{why}, ended");
    }
}

#[test]
fn a_worker_that_a_person_split_or_that_has_the_last_tab_goes_on() {
    use tyller_state::workspace::pane::{PaneAction, SplitDir};
    let mut desk = Desk::new();
    let (tab, pane) = (desk.run().tab, desk.run().pane);
    let split = PaneAction::Split {
        direction: SplitDir::Row,
    };
    for action in [PaneAction::Focus { leaf_id: pane }, split] {
        desk.model.apply_pane(tab, action).unwrap();
    }
    assert!(desk.settled() && desk.terminals.stopped.is_empty());

    let mut desk = Desk::new();
    let tab = desk.run().tab;
    for space in desk.model.spaces_mut() {
        space.tabs.retain(|t| t.id == tab);
    }
    assert!(desk.settled() && desk.terminals.stopped.is_empty());
}

#[test]
fn a_failed_save_keeps_the_tab_until_it_works() {
    let mut desk = Desk::new();
    desk.set(desk.tasks[0], Status::Done);
    // A folder in the place of the file: it cannot be written.
    for name in ["tasks.json", "list.json"] {
        let path = desk.dir.path().join(name);
        desk.save();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        desk.host.tasks.touch(&desk.space);
        let (list, _) = desk.host.tasklists.list_and_dirty(&desk.space).unwrap();
        desk.host.tasklists.restore(&desk.space, list, true);
        desk.save();
        let (open, again) = desk.look(LATER);
        assert!(open && again.is_some(), "{name}: it looks again");
        std::fs::remove_dir(&path).unwrap();
    }
    desk.save();
    desk.saving = true;
    let (open, again) = desk.look(LATER);
    assert!(open && again.is_some(), "a write that can still fail");
    assert!(desk.terminals.stopped.is_empty());
    desk.saving = false;
    assert!(!desk.look(LATER).0);
    let saved = tasks::read(&desk.dir.path().join("tasks.json"));
    let own = saved.iter().find(|t| t.task_id == desk.runs[0]).unwrap();
    assert_eq!(own.report.as_deref(), Some("finished"));
}

#[test]
fn the_tab_of_an_ended_worker_stays_until_its_task_is_closed() {
    for state in [None, Some("stopped"), Some(tasks::STOPPED_BY_PERSON)] {
        let mut desk = Desk::new();
        let (run, now) = (desk.runs[0].clone(), clock());
        // A failure, or no result at all.
        let failed = state.is_none().then_some("failed");
        desk.run().report_state = failed.map(str::to_owned);
        desk.host.leave(&run, state);
        desk.save();
        assert_eq!(desk.look(LATER), (true, None), "{state:?} at {now}");
        assert!(!desk.settled(), "{state:?}");
        assert!(desk.terminals.stopped.is_empty());
    }
}

#[test]
fn a_stop_by_the_coordinator_after_the_task_is_done_closes_at_once() {
    let mut desk = Desk::new();
    desk.set(desk.tasks[0], Status::Done);
    let run = desk.runs[0].clone();
    desk.host.leave(&run, Some("stopped"));
    assert!(!desk.look(0).0);
}

#[test]
fn what_a_worker_was_told_is_saved_with_its_task() {
    let mut desk = Desk::new();
    let run = desk.runs[0].clone();
    desk.run().report_state = None;
    for request in ["m1", "m1", "m2"] {
        let text = format!("Use CSV {request}");
        let told = desk.host.tell(&run, request, &text, (None, None), None);
        told.unwrap();
    }
    let done = |r: &mut Live| r.set_report_state("finished", None, Some("done"));
    done(desk.run());
    assert!(!desk.settled());
    let list = task_list::load(&desk.dir.path().join("list.json")).unwrap();
    let task = list.task(desk.tasks[0]).unwrap();
    let told: Vec<_> = task
        .history
        .iter()
        .filter(|e| e.told())
        .map(|e| (e.by, e.text.as_str()))
        .collect();
    let person = task_list::SetBy::Person;
    assert_eq!(told, [(person, "Use CSV m1"), (person, "Use CSV m2")]);
}
