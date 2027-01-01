//! Replacing a worker, with real processes in real PTYs. Only the clock and the
//! app around the host are synthetic; `scripts/app-lab` runs the whole app.

use super::super::super::coordinator_bot::SpaceKey;
use super::super::super::task_list::{self, Status};
use super::super::delegation::switching::{take_over, Asking, World};
use super::*;
use crate::modules::pty::worker::{spawn_probe, stop_probe, Ended};
use tasks::{Old, Switch, QUIET_MS};
use tyller_control_protocol::hook::HookKind;

const BUILD: &str = "while :; do echo old >> log; sleep 0.02; done";
const STUBBORN: &str = "trap '' HUP; while :; do echo old >> log; sleep 0.02; done";
const REST: &str = "echo old >> log; exec sleep 600";

struct Rig {
    auto: AutoRig,
    owner: Owner,
    task: u32,
    ptys: PtyState,
    ended: Vec<Ended>,
    now: u64,
    always: bool,
    reopened: bool,
    issued: Option<String>,
    /// The switch as it was on disk when the old worker was stopped.
    at_stop: Option<Value>,
}

struct Seen<'a> {
    rig: &'a mut Rig,
}

impl World for Seen<'_> {
    fn epoch(&self, _: &str) -> Option<u64> {
        Some(self.rig.auto.epoch)
    }
    fn always(&self, _: &str) -> bool {
        self.rig.always
    }
    fn look(&self, run: &mut Live) -> u64 {
        run.look(&self.rig.ptys);
        0
    }
    fn reopened(&self, _: &str) -> bool {
        self.rig.reopened
    }
    fn stop(&mut self, host: &mut Workers, run: &str) -> Result<(), String> {
        self.rig.at_stop = Some(self.rig.saved());
        let space = self.rig.auto.space.clone();
        host.stop_worker(("boot", &space), run, |pty| stop_probe(&self.rig.ptys, pty))
    }
    fn issued(&self, _: &str, _: &Switch) -> Option<String> {
        self.rig.issued.clone()
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        for ended in &self.ended {
            kill(ended.pid());
        }
    }
}

fn kill(pid: u32) {
    // SAFETY: a process group that this test started.
    unsafe { libc::kill(-(pid as i32), libc::SIGKILL) };
}

impl Rig {
    /// A task whose worker runs `script` in the folder of the Space.
    fn new(script: &str) -> Self {
        let auto = AutoRig::new(Approval::Always);
        let root = auto.meta.root.clone().unwrap();
        let key = SpaceKey {
            id: auto.space.clone(),
            root,
        };
        let owner = Owner::Bot(key, auto.epoch);
        let list = task_list::tasklist_path(
            &auto._dir.path().join("workspace.json"),
            &auto.space,
            auto.meta.root.as_deref().unwrap(),
        )
        .unwrap();
        let mut host = auto.workers.lock().unwrap();
        host.coordinators.clear();
        host.ensure_tasklist(&auto.space, list);
        host.own_board(&owner).unwrap();
        let made = host.tasklists.agent_create(
            &auto.space,
            None,
            auto.epoch,
            "task",
            "REST API",
            "",
            "GET works",
            1,
        );
        let task = made.unwrap().id;
        drop(host);
        let mut rig = Self {
            auto,
            owner,
            task,
            ptys: PtyState::default(),
            ended: Vec::new(),
            now: clock(),
            always: true,
            reopened: false,
            issued: None,
            at_stop: None,
        };
        rig.start("old", "builder", "codex", script);
        rig.wait_for("old");
        rig
    }

    fn start(&mut self, id: &str, name: &str, provider: &str, script: &str) {
        let number = self.ended.len() as u32 + 10;
        let root = self.auto.meta.root.clone().unwrap();
        let mut command = portable_pty::CommandBuilder::new("/bin/sh");
        command.args(["-c", script]);
        command.cwd(&root);
        let ended = spawn_probe(&self.ptys, number, number, command);
        self.ended.push(ended.clone());
        let mut run = live(&self.auto.space);
        run.name = name.into();
        run.provider = provider.into();
        run.epoch = self.auto.epoch;
        run.coordinator = Some(self.owner.clone());
        (run.pty, run.pane) = (number, number);
        run.started_at = self.now;
        run.updated_at = self.now;
        run.talk = continuation::Talk::new(&root, ended);
        run.talk.checkout = serde_json::from_value(json!({
            "root":root, "task":self.task, "path":root, "dirty":false, "state":"bound"
        }))
        .unwrap();
        let mut host = self.auto.workers.lock().unwrap();
        host.live.insert(id.into(), run);
        let space = &self.auto.space;
        host.tasklists
            .start_run(space, Some(self.task), id, name, false, self.now)
            .unwrap();
    }

    fn log(&self) -> Vec<String> {
        let root = self.auto.meta.root.as_deref().unwrap();
        let text = std::fs::read_to_string(Path::new(root).join("log")).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    }

    fn wait_for(&self, line: &str) {
        let end = std::time::Instant::now() + Duration::from_secs(10);
        while !self.log().iter().any(|l| l == line) {
            assert!(std::time::Instant::now() < end, "no {line} in the log");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn args(&self, id: &str, when: &str) -> Value {
        json!({"task":self.task, "provider":"pi", "name":"rest-next", "requestId":id,
            "brief":"Finish GET and run its tests.", "switch":when})
    }

    fn ask(&self, args: &Value) -> Result<Value, String> {
        let team = self.auto.team();
        let at = Asking {
            meta: &self.auto.meta,
            root: self.auto.meta.root.as_deref().unwrap(),
            team: &team,
            settings: &self.auto.settings,
            model: &self.auto.model,
            registry: None,
            cli: None,
        };
        let mut host = self.auto.workers.lock().unwrap();
        host.ask_switch(&at, &self.owner, args, self.now)
    }

    /// One look of the host loop. A start it allows is really made.
    fn look(&mut self) -> Option<Switch> {
        let workers = std::mem::take(&mut *self.auto.workers.lock().unwrap());
        let (mut host, space, now) = (workers, self.auto.space.clone(), self.now);
        let next = host.step_switches(&space, &mut Seen { rig: self }, now);
        *self.auto.workers.lock().unwrap() = host;
        next
    }

    /// Looks until the old process had real time to end.
    fn look_until_start(&mut self) -> Switch {
        for _ in 0..200 {
            if let Some(next) = self.look() {
                return next;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("no start: {}", self.saved());
    }

    fn begin(&mut self, switch: &Switch) {
        self.start("new", "rest-next", "pi", "echo new >> log; exec sleep 600");
        self.wait_for("new");
        let answer = Ok(json!({"status":"starting"}));
        let mut host = self.auto.workers.lock().unwrap();
        host.switch_started(&self.auto.space, &switch.id, answer, self.now);
    }

    fn saved(&self) -> Value {
        let dir = self.auto.team_path.parent().unwrap();
        let file = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.to_string_lossy().ends_with("switches.json"));
        file.map_or(Value::Null, |f| {
            serde_json::from_slice(&std::fs::read(f).unwrap()).unwrap()
        })
    }

    fn phase(&self) -> String {
        let list = self.saved();
        let last = list.as_array().unwrap().last().unwrap().clone();
        last["phase"].as_str().unwrap().to_owned()
    }

    /// What the Coordinator hears.
    fn told(&self) -> Vec<String> {
        let mut host = self.auto.workers.lock().unwrap();
        let board = host.own_board(&self.owner).unwrap();
        let batch = board.events.take(Path::new("/none"), &self.owner);
        let batch = batch.map(|b| json!(b.test_items()));
        let items = batch.as_ref().and_then(Value::as_array).cloned();
        let text = |item: Value| item["summary"].as_str().map(str::to_owned);
        items
            .unwrap_or_default()
            .into_iter()
            .filter_map(text)
            .collect()
    }

    fn old<T>(&self, change: impl FnOnce(&mut Live) -> T) -> T {
        change(
            self.auto
                .workers
                .lock()
                .unwrap()
                .live
                .get_mut("old")
                .unwrap(),
        )
    }

    fn alive(&self, index: usize) -> bool {
        !Ended::earlier(self.ended[index].pid()).now()
    }

    /// Only the files are left, as after a crash of the app.
    fn restart(&mut self) {
        let live = {
            let mut host = self.auto.workers.lock().unwrap();
            host.tasks.touch(&self.auto.space);
            tasks::flush_after_lock(&Mutex::default(), host.take_task_writes());
            std::mem::take(&mut host.live)
        };
        drop(live);
        let root = self.auto.meta.root.as_deref().unwrap();
        let workspace = self.auto._dir.path().join("workspace.json");
        let mut host = Workers::default();
        let runs = team_store::tasks_path(&workspace, &self.auto.space, root).unwrap();
        host.tasks.ensure(&self.auto.space, runs);
        let list = task_list::tasklist_path(&workspace, &self.auto.space, root).unwrap();
        host.ensure_tasklist(&self.auto.space, list);
        host.own_board(&self.owner).unwrap();
        *self.auto.workers.lock().unwrap() = host;
    }

    /// The new worker wrote only after the last line of the old one.
    fn one_writer_at_a_time(&self) {
        let log = self.log();
        let first = log.iter().position(|l| l == "new").unwrap();
        assert!(log[first..].iter().all(|l| l == "new"), "{log:?}");
        assert_eq!(log.iter().filter(|l| *l == "new").count(), 1);
        assert_eq!(self.ended.len(), 2, "exactly one replacement");
    }
}

#[test]
fn silence_is_no_safe_point_but_the_end_of_a_turn_is() {
    let mut rig = Rig::new(REST);
    let reply = rig.ask(&rig.args("r1", "safe")).unwrap();
    assert_eq!(reply["status"], "switching");
    assert!(rig.look().is_none() && rig.told().is_empty());
    // Hours of silence, asked about once.
    rig.now += QUIET_MS + 1;
    assert!(rig.look().is_none());
    let told = rig.told();
    assert!(
        told.len() == 1 && told[0].contains("nothing proves"),
        "{told:?}"
    );
    rig.now += 20 * QUIET_MS;
    assert!(rig.look().is_none() && rig.told().is_empty());
    assert!(rig.alive(0) && rig.phase() == "waiting");

    // A question for permission is no end of a turn.
    rig.old(|run| run.hands.event(HookKind::PermissionRequest, 5));
    assert!(rig.look().is_none() && rig.alive(0));
    rig.old(|run| run.hands.event(HookKind::Stop, 6));
    let next = rig.look_until_start();
    assert!(!rig.alive(0), "proven gone before the start");
    let at_stop = rig.at_stop.take().unwrap();
    assert_eq!(at_stop[0]["phase"], "stopping", "saved before the stop");
    assert!(next.old.interrupted && next.args["newWorker"] == true);
    assert!(next.args.get("switch").is_none());
    rig.begin(&next);
    rig.one_writer_at_a_time();
    assert_eq!(rig.phase(), "done");
    assert!(rig.told()[0].starts_with("rest-next · progress · "));
}

#[test]
fn the_owner_can_say_not_to_wait() {
    let mut rig = Rig::new(BUILD);
    rig.ask(&rig.args("r1", "safe")).unwrap();
    assert!(rig.look().is_none());
    rig.ask(&rig.args("r2", "now")).unwrap();
    let next = rig.look_until_start();
    assert_eq!(next.id, "r2");
    rig.begin(&next);
    rig.one_writer_at_a_time();
    let saved = rig.saved();
    assert_eq!(saved[0]["error"], "replaced_by_newer_request");
    assert!(rig.look().is_none(), "nothing is left to do");
}

#[test]
fn a_busy_worker_goes_on_until_its_report() {
    let mut rig = Rig::new(BUILD);
    rig.ask(&rig.args("r1", "safe")).unwrap();
    for _ in 0..3 {
        let before = rig.log().len();
        assert!(rig.look().is_none());
        std::thread::sleep(Duration::from_millis(80));
        assert!(rig.log().len() > before, "it still works");
    }
    rig.old(|run| run.set_report_state("GET is half done", None, Some("done")));
    let next = rig.look_until_start();
    assert!(!next.old.interrupted);
    let brief = take_over(&next.old, "Finish GET");
    assert!(brief.contains("GET is half done") && brief.contains("not committed"));
    rig.begin(&next);
    rig.one_writer_at_a_time();
}

#[test]
fn a_process_that_ignores_the_stop_lets_nobody_else_start() {
    let mut rig = Rig::new(STUBBORN);
    rig.ask(&rig.args("r1", "now")).unwrap();
    assert!(rig.look().is_none());
    std::thread::sleep(Duration::from_millis(300));
    assert!(rig.look().is_none() && rig.alive(0) && rig.phase() == "stopping");
    let spawn = json!({"task":rig.task,"requestId":"other"});
    let allows = |rig: &Rig| {
        let host = rig.auto.workers.lock().unwrap();
        host.switch_allows(&rig.auto.space, "agent_spawn", &spawn)
    };
    assert!(allows(&rig).unwrap_err().starts_with("switch_running"));
    rig.now += 60_000;
    assert!(rig.look().is_none());
    assert_eq!(rig.phase(), "failed");
    let told = rig.told();
    assert!(
        told[0].contains("failed") && told[0].contains("still runs"),
        "{told:?}"
    );
    // Nor by another request, nor on any other way to a worker.
    let again = rig.ask(&rig.args("r2", "now")).unwrap_err();
    assert!(again.starts_with("worker_still_running"), "{again}");
    assert!(allows(&rig)
        .unwrap_err()
        .starts_with("worker_still_running"));
    let blocked = |rig: &Rig| {
        let host = rig.auto.workers.lock().unwrap();
        host.tasks
            .switches
            .check(&rig.auto.space, rig.task)
            .is_err()
    };
    assert!(blocked(&rig));
    rig.restart();
    assert!(blocked(&rig), "also after a restart");
    kill(rig.ended[0].pid());
    for _ in 0..200 {
        if !blocked(&rig) {
            return assert!(allows(&rig).is_ok() && rig.ended.len() == 1);
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("the task stays blocked");
}

#[test]
fn a_restart_goes_on_from_every_step() {
    // While it waits: the app took the worker with it.
    let mut rig = Rig::new(BUILD);
    rig.ask(&rig.args("r1", "safe")).unwrap();
    assert!(rig.look().is_none());
    rig.restart();
    assert!(
        rig.look().is_none() && rig.alive(0),
        "its process still runs"
    );
    assert_eq!(rig.phase(), "stopping");
    kill(rig.ended[0].pid());
    let next = rig.look_until_start();
    assert!(next.old.interrupted);
    {
        let host = rig.auto.workers.lock().unwrap();
        assert_eq!(host.tasks.finished(&rig.auto.space)[0].state, "stopped");
    }

    // Before the start answered: nobody knows, so nobody starts again.
    rig.restart();
    assert!(rig.look().is_none());
    assert_eq!(rig.phase(), "failed");
    assert!(rig.told()[0].contains("not known"));
    assert_eq!(rig.saved()[0]["error"], "start_uncertain");
    assert!(rig.look().is_none() && rig.ended.len() == 1);
}

#[test]
fn a_start_that_was_recorded_is_not_made_again() {
    let mut rig = Rig::new(REST);
    rig.ask(&rig.args("r1", "now")).unwrap();
    let next = rig.look_until_start();
    assert_eq!(next.request(), "switch/r1/1");
    rig.issued = Some("new".into());
    rig.restart();
    assert!(rig.look().is_none());
    assert_eq!(
        (rig.phase().as_str(), &rig.saved()[0]["newRun"]),
        ("done", &json!("new"))
    );
}

#[test]
fn an_agent_that_came_back_in_the_old_tab_stays_the_only_one() {
    let mut rig = Rig::new(BUILD);
    rig.ask(&rig.args("r1", "now")).unwrap();
    {
        // As saved for a tab of the real workspace.
        let mut host = rig.auto.workers.lock().unwrap();
        let mut switch = host.tasks.switches.list(&rig.auto.space)[0].clone();
        switch.old.pane = Some("pane".into());
        host.tasks.switches.put(&rig.auto.space, switch).unwrap();
    }
    kill(rig.ended[0].pid());
    rig.reopened = true;
    rig.restart();
    assert!(rig.look().is_none());
    assert_eq!(rig.saved()[0]["error"], "reopened");
}

#[test]
fn a_refused_start_is_tried_again_only_when_nothing_ran() {
    let mut rig = Rig::new(REST);
    rig.ask(&rig.args("r1", "now")).unwrap();
    let mut next = rig.look_until_start();
    let answer = |rig: &Rig, answer| {
        let mut host = rig.auto.workers.lock().unwrap();
        host.switch_started(&rig.auto.space, "r1", answer, rig.now);
    };
    for n in 2..=3 {
        answer(&rig, Err("stale_context".into()));
        assert!(rig.look().is_none(), "not at once");
        rig.now += 5_000;
        next = rig.look().unwrap();
        assert_eq!(next.request(), format!("switch/r1/{n}"));
    }
    // A full Space only waits.
    answer(&rig, Ok(json!({"status":"limit_reached"})));
    assert_eq!(rig.look().unwrap().request(), "switch/r1/4");
    answer(
        &rig,
        Ok(json!({"status":"failed","advice":"This agent is not installed."})),
    );
    assert!(rig.look().is_none() && rig.phase() == "failed");
    assert!(rig.told()[0].contains("not installed"));
    assert_eq!(next.old.run, "old");
}

#[test]
fn what_cannot_be_replaced_stops_nothing() {
    let rig = Rig::new(BUILD);
    let args = rig.args("r1", "now");
    let with = |key: &str, value: Value| {
        let mut args = args.clone();
        args[key] = value;
        args
    };
    let long = "x".repeat(8100);
    for (args, code) in [
        (with("provider", json!("nobody")), "unknown_agent"),
        (with("task", json!(99)), "not_found"),
        (with("brief", json!(" ")), "incomplete_brief"),
        (with("brief", json!(long)), "prompt_too_large"),
        (
            with("doneMeans", json!("Another goal")),
            "criteria_not_saved",
        ),
    ] {
        let error = rig.ask(&args).unwrap_err();
        assert!(error.starts_with(code), "{code}: {error}");
    }
    rig.old(|run| run.taken_over = true);
    assert!(rig.ask(&args).unwrap_err().starts_with("switch_not_yours"));
    rig.old(|run| run.taken_over = false);
    let other = Owner::Terminal(2);
    let owner = rig.old(|run| run.coordinator.replace(other));
    assert!(rig.ask(&args).unwrap_err().starts_with("switch_not_yours"));
    rig.old(|run| run.coordinator = owner);
    // The owner approves each worker, so ending one is theirs too.
    rig.auto.write_team(|team| {
        team.approval = Some(Approval::Ask);
        team.access = Default::default();
    });
    if !rig.auto.team().full_access() {
        assert!(rig
            .ask(&args)
            .unwrap_err()
            .starts_with("switch_not_allowed"));
    }
    rig.auto
        .write_team(|team| team.approval = Some(Approval::Always));
    // An ordinary start is refused elsewhere and never becomes a switch.
    {
        let host = rig.auto.workers.lock().unwrap();
        let spawn = json!({"task":rig.task,"provider":"pi","requestId":"r0"});
        host.switch_allows(&rig.auto.space, "agent_spawn", &spawn)
            .unwrap();
    }
    assert!(rig.saved().is_null() && rig.alive(0), "nothing was saved");

    // The same call again is the same switch, another one under its id is refused.
    let reply = rig.ask(&args).unwrap();
    assert_eq!(rig.ask(&args).unwrap(), reply);
    assert_eq!(
        rig.ask(&with("name", json!("b"))).unwrap_err(),
        "request_conflict"
    );
    assert_eq!(rig.saved().as_array().unwrap().len(), 1);
}

#[test]
fn a_person_or_a_closed_task_ends_the_wait() {
    for (what, code) in [
        ("person", "taken_over"),
        ("closed", "task_closed"),
        ("ask", "not_allowed"),
    ] {
        let mut rig = Rig::new(BUILD);
        rig.ask(&rig.args("r1", "now")).unwrap();
        match what {
            "person" => rig.old(|run| run.taken_over = true),
            "ask" => rig.always = false,
            _ => {
                let mut host = rig.auto.workers.lock().unwrap();
                let revision = host
                    .tasklists
                    .task(&rig.auto.space, rig.task)
                    .unwrap()
                    .revision;
                let change = task_list::Change {
                    status: Some(Status::Done),
                    ..Default::default()
                };
                let space = &rig.auto.space;
                host.tasklists
                    .update_person(space, rig.task, revision, change, 2)
                    .unwrap();
            }
        }
        assert!(rig.look().is_none());
        assert_eq!(rig.saved()[0]["error"], code);
        assert!(rig.alive(0) && rig.at_stop.is_none(), "{what}");
    }
}

#[test]
fn a_stop_that_cannot_be_saved_is_not_sent() {
    let mut rig = Rig::new(BUILD);
    rig.ask(&rig.args("r1", "now")).unwrap();
    let dir = rig.auto.team_path.parent().unwrap().to_owned();
    let find = |e: std::fs::DirEntry| e.path().to_string_lossy().ends_with("switches.json");
    let file = std::fs::read_dir(&dir).unwrap().map(Result::unwrap);
    let file = file
        .map(|e| (e.path(), find(e)))
        .find(|(_, own)| *own)
        .unwrap()
        .0;
    // Nothing can be renamed over a folder that is not empty.
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir_all(file.join("x")).unwrap();
    assert!(rig.look().is_none());
    assert!(rig.alive(0) && rig.at_stop.is_none());
    std::fs::remove_dir_all(&file).unwrap();
    assert!(rig.look_until_start().starting);
}

#[test]
fn an_unknown_process_is_no_proof_of_its_end() {
    let unknown = Old {
        pids: vec![0],
        ..Default::default()
    };
    assert!(!unknown.gone());
}
