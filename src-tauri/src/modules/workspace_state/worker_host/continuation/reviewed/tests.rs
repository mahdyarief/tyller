use super::super::super::super::coordinator_bot::SpaceKey;
use super::super::super::delegation::{tests::role_less_team, Board};
use super::super::super::tests::live;
use super::*;

struct Rig {
    dir: tempfile::TempDir,
    root: String,
    workers: Workers,
    owner: Owner,
    task: u32,
}

/// Worker "Oak" of the Coordinator reported on its task in run "run".
fn rig() -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("root");
    std::fs::create_dir(&root).unwrap();
    let root = root.to_string_lossy().into_owned();
    let key = SpaceKey {
        id: "space".into(),
        root: root.clone(),
    };
    let mut rig = Rig {
        dir,
        root,
        workers: Workers::default(),
        owner: Owner::Bot(key, 5),
        task: 0,
    };
    let lists = &mut rig.workers.tasklists;
    let task = lists.create_with_criteria("space", "Push #4", "", "Pushed", 1);
    rig.task = task.unwrap().id;
    rig.hire("run", "Oak", "s-1");
    rig
}

impl Rig {
    fn path(&self) -> std::path::PathBuf {
        self.dir.path().join("workspace.json")
    }

    fn hire(&mut self, id: &str, name: &str, session: &str) {
        let mut run = live("space");
        run.epoch = 5;
        run.name = name.into();
        run.coordinator = Some(self.owner.clone());
        run.talk = Talk::new(&self.root, Ended::fake(true));
        run.talk.seen(session);
        run.set_report("Pushed as abc123", None);
        self.workers.live.insert(id.into(), run);
        let lists = &mut self.workers.tasklists;
        lists
            .start_run("space", Some(self.task), id, name, false, 1)
            .unwrap();
    }

    fn args(&self, request: &str) -> Value {
        json!({"name":"Oak","brief":"Show the pushed commit","task":self.task,"requestId":request})
    }

    fn review(&mut self, open: bool) -> Reviewed {
        let (path, owner, args) = (self.path(), self.owner.clone(), self.args("review"));
        let call = ("run", &args);
        self.workers
            .reviewed(&path, &owner, call, |_| open)
            .unwrap()
    }

    fn prior(&mut self) -> Prior {
        match self.review(false) {
            Reviewed::Go(prior) => prior,
            Reviewed::Answer(answer) => panic!("{answer}"),
        }
    }

    fn answer(&mut self, open: bool) -> Value {
        match self.review(open) {
            Reviewed::Go(_) => panic!("a worker may start"),
            Reviewed::Answer(answer) => answer,
        }
    }

    fn member(&self) -> Member {
        Member {
            provider: "codex".into(),
            tab_name: "Oak".into(),
            brief: "more".into(),
            origin: Some("run".into()),
            task: Some(self.task),
            ..Member::default()
        }
    }

    /// The session the next run would go on with.
    fn resume(&self) -> Option<String> {
        let at = Place {
            model: &Workspace::new(),
            space: "space",
            root: &self.root,
            epoch: 5,
            coordinator: Some(self.owner.clone()),
        };
        self.workers.resume(&at, &self.member())
    }

    /// Tyller closes while the worker runs. Its terminal does not come back.
    fn restart(&mut self) {
        let path = self.path();
        self.workers.keep_workers(&path);
        let mut lost = tasks::Task::running("run", &self.workers.live["run"]);
        lost.state = "unknown".into();
        let tasklists = std::mem::take(&mut self.workers.tasklists);
        self.workers = Workers {
            tasklists,
            ..Workers::default()
        };
        let finished = &mut self.workers.tasks.finished;
        finished.insert("space".into(), vec![lost]);
    }
}

#[test]
fn the_reviewed_run_decides_and_not_its_name() {
    let mut rig = rig();
    let prior = rig.prior();
    let mut other = rig.workers.past("run").unwrap();
    other.run = "other".into();
    let reviewed = rig.workers.past("run").unwrap();
    let name = json!("Oak");
    assert!(reviewed.picked(Some(&prior), &name) && !other.picked(Some(&prior), &name));
    assert!(reviewed.picked(None, &name) && other.picked(None, &name));
    assert!(reviewed.picked(Some(&prior), &json!("Old name")));
    assert_eq!(rig.resume().as_deref(), Some("s-1"));
}

#[test]
fn a_second_review_gets_the_worker_of_the_first() {
    let mut rig = rig();
    let mut board = Board::new(rig.owner.clone(), 5);
    let mut first = rig.args("first");
    first["provider"] = json!("codex");
    first["origin"] = json!("run");
    let team = role_less_team();
    board.propose(&first, &team, &Settings::default()).unwrap();
    rig.workers.bots.insert("space".into(), board);
    assert_eq!(rig.answer(false)["status"], "already_proposed");
    // The first review itself may repeat its request.
    let (path, owner, args) = (rig.path(), rig.owner.clone(), rig.args("first"));
    let again = rig
        .workers
        .reviewed(&path, &owner, ("run", &args), |_| false);
    assert!(matches!(again, Ok(Reviewed::Go(_))));

    rig.workers.bots.clear();
    rig.hire("next", "Oak 2", "s-2");
    rig.workers.live.get_mut("next").unwrap().report_state = None;
    let answer = rig.answer(false);
    assert_eq!(answer["status"], "already_continued");
    assert_eq!(answer["runId"], "next");
}

#[test]
fn a_worker_that_left_goes_on_after_many_exits_and_a_reused_name() {
    let mut rig = rig();
    rig.workers.retire("run");
    let reviewed = rig.task;
    let lists = &mut rig.workers.tasklists;
    let other = lists.create_with_criteria("space", "Other", "", "Done", 1);
    rig.task = other.unwrap().id;
    for i in 0..9 {
        let id = format!("later-{i}");
        rig.hire(&id, if i == 0 { "Oak" } else { &id }, &format!("t-{i}"));
        rig.workers.retire(&id);
    }
    assert!(rig.workers.past("run").is_none());
    rig.hire("namesake", "Oak", "t-9");
    rig.task = reviewed;
    let prior = rig.prior();
    assert!(prior.why.is_none());
    rig.workers.forget_exited("space", 5);
    assert_eq!(rig.resume().as_deref(), Some("s-1"));
    assert_eq!(rig.workers.past("run").unwrap().name, "Oak");
}

#[test]
fn a_worker_of_a_person_or_another_activation_is_blocked() {
    let mut rig = rig();
    let path = rig.path();
    rig.workers.keep_workers(&path);
    let run = rig.workers.live.get_mut("run").unwrap();
    (run.manual, run.taken_over) = (true, true);
    run.talk.lose();
    let answer = rig.answer(false);
    assert_eq!(
        (&answer["outcome"], &answer["reason"]),
        (&json!("blocked"), &json!(TAKEN))
    );
    // Also when Tyller restarts while the person has it.
    rig.restart();
    assert_eq!(rig.answer(false)["reason"], TAKEN);

    let mut rig = self::rig();
    rig.restart();
    let Owner::Bot(key, _) = rig.owner.clone() else {
        unreachable!()
    };
    rig.owner = Owner::Bot(key, 6);
    assert_eq!(rig.answer(false)["reason"], NO_RECORD);
}

#[test]
fn after_a_restart_the_conversation_goes_on_once_its_terminal_is_gone() {
    let mut rig = rig();
    rig.restart();
    assert_eq!(rig.answer(true)["reason"], OPEN_AGAIN);
    assert!(rig.workers.past("run").is_none());
    assert!(rig.prior().why.is_none());
    assert_eq!(rig.resume().as_deref(), Some("s-1"));
}

#[test]
fn an_interrupted_follow_up_never_resumes_and_a_started_one_is_the_answer() {
    let mut rig = rig();
    let (path, owner, member) = (rig.path(), rig.owner.clone(), rig.member());
    let begun = Begun::new(&path, Some(&owner), &member);
    rig.restart();
    let reply = rig.answer(false);
    assert_eq!(reply["status"], "blocked");
    assert_eq!(reply["reason"], INTERRUPTED);
    assert_eq!(rig.resume(), None);

    begun.started(rig.task, "next");
    let answer = rig.answer(false);
    assert_eq!(answer["status"], "already_continued");
    assert_eq!(answer["runId"], "next");

    begun.undo();
    rig.workers.exited.clear();
    assert!(rig.prior().why.is_none());
    assert_eq!(rig.resume().as_deref(), Some("s-1"));
}

#[test]
fn without_its_folder_a_new_conversation_gets_the_old_result_as_a_quote() {
    let mut rig = rig();
    rig.restart();
    rig.workers.tasks.finished.get_mut("space").unwrap()[0].report = Some("Pushed \"abc\"".into());
    std::fs::remove_dir(&rig.root).unwrap();
    let prior = rig.prior();
    assert_eq!(prior.why, Some(NO_FOLDER));
    assert_eq!(rig.resume(), None);
    let brief = prior.brief("Show the pushed commit");
    assert!(brief.starts_with("Show the pushed commit\n"));
    assert!(brief.contains("read-only") && brief.contains(r#""Pushed \"abc\"""#));

    let long = Prior {
        result: Some("é\n".repeat(4000)),
        ..prior
    };
    for size in [10, 7000, MAX_BRIEF - 900, MAX_BRIEF - 5, MAX_BRIEF] {
        let own = "b".repeat(size);
        let brief = long.brief(&own);
        assert!(
            brief.starts_with(&own) && brief.len() <= MAX_BRIEF,
            "{size}"
        );
    }
}

#[test]
fn an_ordinary_assignment_finds_the_worker_that_a_restart_ended() {
    let mut rig = rig();
    let args = rig.args("owner");
    assert_eq!(rig.workers.lost_run("space", &args), None, "it is open");
    rig.restart();
    assert_eq!(rig.workers.lost_run("space", &args).as_deref(), Some("run"));
    assert_eq!(rig.prior().why, None);
    assert_eq!(rig.resume().as_deref(), Some("s-1"));
    // The first try remembered it. The next one finds it again.
    assert_eq!(rig.workers.lost_run("space", &args).as_deref(), Some("run"));
    let other = json!({"name":"Elm","task":rig.task});
    assert_eq!(rig.workers.lost_run("space", &other), None);
    assert_eq!(rig.workers.lost_run("space", &json!({"name":"Oak"})), None);
}
