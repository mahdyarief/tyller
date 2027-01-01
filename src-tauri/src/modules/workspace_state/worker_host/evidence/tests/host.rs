//! The host transitions on either side of PTY spawn, using real Git and
//! task storage but synthetic worker terminals and Space settings.
use super::super::{close::Snapshot, Frame, Report, Start};
use super::{commit, compatible, Fixture};
use crate::modules::workspace_state::{
    task_list::{
        self as list,
        flow::{self, Flow, Kind, Phase},
        Change, Status,
    },
    worker_host::{self as host, delegation, Member, Team, Workers},
    worker_roles::CoordinatorAccess,
    SpaceMeta, Workspace, WorkspaceCommand, WorkspaceEnv,
};
use serde_json::{json, Value};
use std::path::Path;

#[cfg(unix)]
mod pulls;
mod results;
mod retry;

const S: &str = "space";
struct Run {
    f: Fixture,
    h: Workers,
    team: Team,
    meta: SpaceMeta,
}
impl Run {
    fn new(access: CoordinatorAccess) -> Self {
        let f = Fixture::new();
        let mut model = Workspace::new();
        model
            .apply(
                WorkspaceCommand::CreateSpace {
                    name: "Shop".into(),
                    root: Some(f.scope.root.clone()),
                    env: WorkspaceEnv::Local,
                },
                1.0,
            )
            .unwrap();
        let meta = SpaceMeta {
            id: S.into(),
            ..model.spaces()[0].meta.clone()
        };
        let team = Team {
            access: Some(access),
            mcp: true,
            ..Team::default()
        };
        let mut h = Workers::default();
        let l = &mut h.tasklists;
        for title in ["Combined", "api", "client"] {
            l.create(S, title, "", 1).unwrap();
        }
        l.edit(S, |list| {
            list.tasks[0].flow = Some(Flow::new(Kind::RiskyFix))
        });
        for id in [2, 3] {
            l.set_parent(S, id, 1).unwrap();
        }
        Self { f, h, team, meta }
    }
    fn epoch(&self) -> u64 {
        self.meta
            .orchestration
            .unwrap_or_default()
            .activation_epoch
            .into()
    }
    fn frame(&self) -> Frame {
        Frame::get(
            &self.h.tasklists,
            S,
            &self.f.scope.root,
            self.epoch(),
            &self.team,
            1,
        )
        .unwrap()
    }
    fn begin(&mut self, id: u32, name: &str, phase: Phase) -> Result<(), String> {
        let checkout = match id {
            2 => &self.f.api,
            3 => &self.f.client,
            _ => &self.f.integration,
        };
        let check =
            if self.row()["combined"] == true && matches!(phase, Phase::Test | Phase::Review) {
                let capture = || Start::new(self.frame(), checkout.clone(), name.into(), phase);
                let prepared = capture().probe(&self.f.repo.registry);
                Start::confirm(Some(capture()), prepared)?
            } else {
                None
            };
        let member = Member {
            task: Some(id),
            phase: Some(phase),
            ..Default::default()
        };
        let mut live = host::tests::live(S);
        live.talk.checkout = Some(checkout.clone());
        live.name = name.into();
        live.epoch = self.epoch();
        self.h.live.insert(name.into(), live);
        let lists = &mut self.h.tasklists;
        flow::may_start(lists.list(S).unwrap(), id, name, Some(phase), false)
            .map_err(|e| e.message)?;
        lists.start_member((S, id), name, &member, name, false, Some(checkout))?;
        if let Some((start, next)) = check {
            start.save(lists, next);
        }
        Ok(())
    }
    fn report(&mut self, name: &str, mut args: Value) -> Result<Value, String> {
        args["state"] = json!("done");
        args["message"] = json!("result");
        args["verified"] = json!("checked compatibility");
        args["files"] = if self.non_code() {
            json!("none")
        } else {
            json!("api, client")
        };
        let h = &mut self.h;
        let run = h.live.get_mut(name).unwrap();
        let read = || Report::read(&h.tasklists, &self.meta, &self.team, name, run);
        let prepared = match read()? {
            Some(saved) => saved.probe(&self.f.repo.registry, &args)?,
            None => None,
        };
        let args = delegation::report::whole("task_report", &args)?;
        let check = Report::confirm(read()?, prepared, &mut h.tasklists)?;
        let receipt = delegation::worker_call(
            "task_report",
            &args,
            &self.meta,
            (name.into(), run),
            (&mut h.tasks, &mut h.tasklists),
            (&mut h.report_seq, None),
            (true, false),
        )?;
        if let Some((frame, next)) = check {
            frame.save(&mut h.tasklists, next);
        }
        Ok(receipt)
    }
    fn non_code(&self) -> bool {
        self.h
            .tasklists
            .task(S, 1)
            .unwrap()
            .flow
            .as_ref()
            .unwrap()
            .non_code()
    }
    fn part(&mut self, id: u32, name: &str) {
        self.begin(id, name, Phase::Execute).unwrap();
        self.report(name, json!({})).unwrap();
        self.close_part(id);
    }
    fn close_part(&mut self, id: u32) {
        let l = &mut self.h.tasklists;
        let rev = l.task(S, id).unwrap().revision;
        let worker = l.worker(S, id, &self.h.live);
        l.agent_update_detail(
            S,
            None,
            id,
            rev,
            Change {
                status: Some(Status::Done),
                note: Some("Checked result".into()),
                ..Default::default()
            },
            worker,
            10,
        )
        .unwrap();
    }
    fn parts(&mut self) {
        self.part(2, "api-1");
        self.part(3, "client-1");
    }
    fn review(&mut self, name: &str) {
        self.begin(1, name, Phase::Review).unwrap();
        self.report(name, json!({"reviewResult":"passed"})).unwrap();
    }
    fn test(&mut self, name: &str) {
        self.begin(1, name, Phase::Test).unwrap();
        let passed = 1 + u32::from(compatible(self.f.path()));
        self.report(name, json!({"passed":passed,"total":2}))
            .unwrap();
    }
    fn row(&self) -> Value {
        let task = self.h.tasklists.task(S, 1).unwrap();
        let mut value = json!({});
        host::tasks::add_flow(&mut value, task, task.flow.as_ref().unwrap(), true);
        assert!(!value.to_string().contains(&self.f.scope.root));
        value
    }
    fn close(&mut self, passed: u32, total: u32) -> Result<Status, String> {
        let files = if self.non_code() {
            json!([])
        } else {
            json!(["api", "client"])
        };
        let check = (self.row()["combined"] == true)
            .then(|| Snapshot(self.frame()).probe(&self.f.repo.registry));
        let lists = &mut self.h.tasklists;
        let permit = check
            .map(|c| c.confirm(lists, &self.meta, &self.team, &self.f.repo.registry))
            .transpose()?;
        let mut change = Change {
            candidate: permit,
            status: Some(Status::Done),
            ..Default::default()
        };
        let old = lists.task(S, 1).unwrap();
        let args = json!({"summary":{"done":"All","parts":["API","Client"],"files":files,"passed":passed,"total":total,"unchecked":"none"}});
        delegation::flow::merge(&mut change, old, &args, &self.team, &mut Default::default())?;
        change.coordinator(old, &args)?;
        let worker = lists.worker(S, 1, &self.h.live);
        lists
            .agent_update_detail(S, None, 1, old.revision, change, worker, 90)
            .map(|t| t.status)
            .map_err(|e| e.message)
    }
    fn restart(&mut self) {
        let path = self.f._home.path().join("host-tasks.json");
        let bytes = list::encode_list(self.h.tasklists.list(S).unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        self.h = Workers::default();
        self.h.ensure_tasklist(S, path);
    }
}
#[test]
fn failed_combination_repair_restart_and_close_in_both_modes() {
    for access in [CoordinatorAccess::Full, CoordinatorAccess::Limited] {
        let mut r = Run::new(access);
        r.parts();
        assert!(r.row()["combinedParts"][0]["commit"].is_string());
        assert!(r.begin(1, "old", Phase::Review).is_err());
        r.begin(1, "integrator", Phase::Execute).unwrap();
        r.f.merge();
        r.report("integrator", json!({})).unwrap();
        assert!(!compatible(r.f.path()));
        r.review("first-review");
        assert!(r.close(2, 2).is_err(), "no self-test");
        r.test("first-test");
        assert_eq!(r.row()["testOutcome"], "failed");
        assert!(r
            .report("first-test", json!({"passed":2,"total":2}))
            .is_err());
        assert!(r.close(2, 2).is_err());
        assert!(r.close(1, 2).is_err());
        assert!(delegation::flow::repairable(r.h.tasklists.tasks(S), 1, 3));
        assert!(!delegation::flow::repairable(r.h.tasklists.tasks(S), 2, 3));
        commit(Path::new(&r.f.client.path), "client", "2,1");
        r.part(3, "client-2");
        assert!(r.begin(1, "missing", Phase::Review).is_err());
        r.begin(1, "integrator-2", Phase::Execute).unwrap();
        r.f.git(&["merge", "--no-edit", "client-work"]);
        r.report("integrator-2", json!({})).unwrap();
        assert!(compatible(r.f.path()));
        assert!(r.close(2, 2).is_err());
        r.review("review-2");
        r.test("test-2");
        r.f.git(&["commit", "--allow-empty", "-m", "new tip"]);
        assert!(r.close(2, 2).is_err());
        assert_eq!(r.row()["phase"], "review");
        assert!(r.row()["testOutcome"].is_null());
        r.review("review-3");
        r.test("test-3");
        assert!(r.close(4, 4).is_err(), "numbers must match");
        let stale = Snapshot(r.frame()).probe(&r.f.repo.registry);
        r.team.revision += 1;
        assert!(stale
            .confirm(&mut r.h.tasklists, &r.meta, &r.team, &r.f.repo.registry)
            .is_err());
        r.restart();
        assert_eq!(r.close(2, 2), Ok(Status::Done));
        assert_eq!(r.row()["testOutcome"], "passed");
        assert_eq!(r.row()["testPolicy"], "must_pass");
        assert_eq!(
            r.f.repo.git(&["rev-parse", "HEAD"]).trim(),
            r.f.integration.base.as_deref().unwrap()
        );
        eprintln!("{access:?} old base rejected, failed 1/2 and spoofed 2/2 rejected, fixed and merged, new tip rejected, fresh checks, restart, Done 2/2");
    }
}
#[test]
fn changed_review_cannot_be_replayed_and_owner_keeps_manual_control() {
    let mut r = Run::new(CoordinatorAccess::Limited);
    r.parts();
    r.f.merge();
    r.begin(1, "review", Phase::Review).unwrap();
    assert!(r.report("review", json!({})).is_err());
    let path = r.f.path().join("dirty");
    std::fs::write(&path, "edit").unwrap();
    assert!(r
        .report("review", json!({"reviewResult":"passed"}))
        .is_err());
    std::fs::remove_file(path).unwrap();
    assert!(r
        .report("review", json!({"reviewResult":"passed"}))
        .is_err());
    assert!(r.close(2, 2).is_err());
    let rev = r.frame().revision;
    let done =
        r.h.tasklists
            .edit(S, |l| {
                list::person_update(
                    l,
                    1,
                    rev,
                    Change {
                        status: Some(Status::Done),
                        ..Default::default()
                    },
                    10,
                )
            })
            .unwrap();
    assert_eq!(done.task.status, Status::Done);
}

#[test]
fn a_new_plan_needs_new_part_attempts_even_after_restart() {
    let mut r = Run::new(CoordinatorAccess::Full);
    let plan = |verify: &str| json!({"plan":{"goal":"Compatible endpoints","parts":[{"work":"Serve","worker":"api-1","files":"api"},{"work":"Call","worker":"client-1","files":"client"}],"verify":verify}});
    r.h.tasklists.edit(S, |l| {
        let root = &mut l.tasks[0];
        root.flow = Some(Flow::new(Kind::Feature));
        root.flow = flow::merge(root, &plan("Test")).unwrap();
    });
    r.parts();
    r.f.merge();
    r.review("review");
    let old = r.frame();
    let pending = Start::new(
        old.clone(),
        r.f.integration.clone(),
        "pending".into(),
        Phase::Test,
    )
    .probe(&r.f.repo.registry);
    let lists = &mut r.h.tasklists;
    let root = lists.task(S, 1).unwrap();
    let change = Change {
        flow: flow::merge(root, &plan("Test both versions")).unwrap(),
        ..Default::default()
    };
    lists
        .agent_update_detail(S, None, 1, root.revision, change, Default::default(), 50)
        .unwrap();
    assert_ne!(r.frame().scope.generation, old.scope.generation);
    let now = Start::new(
        r.frame(),
        r.f.integration.clone(),
        "pending".into(),
        Phase::Test,
    );
    assert!(Start::confirm(Some(now), pending).is_err());
    assert!(r.report("client-1", json!({})).is_err());
    r.restart();
    assert!(r.row()["combinedParts"][0]["commit"].is_null());
    assert!(r.close(2, 2).is_err());
    assert!(r.begin(1, "too-early", Phase::Review).is_err());
    r.part(2, "api-2");
    commit(Path::new(&r.f.client.path), "client", "2,1");
    r.part(3, "client-2");
    r.f.git(&["merge", "--no-edit", "client-work"]);
    r.review("new-review");
    r.test("new-test");
    assert_eq!(r.close(2, 2), Ok(Status::Done));
}

#[test]
fn failed_review_empty_tests_and_lost_access_are_not_success() {
    let mut r = Run::new(CoordinatorAccess::Limited);
    commit(Path::new(&r.f.client.path), "client", "2,1");
    r.parts();
    r.f.merge();
    r.begin(1, "findings", Phase::Review).unwrap();
    r.report("findings", json!({"reviewResult":"failed"}))
        .unwrap();
    assert_eq!(r.row()["phase"], "review");
    assert_eq!(r.row()["reviewResult"], "failed");
    assert!(r
        .report("findings", json!({"reviewResult":"passed"}))
        .is_err());
    r.review("approved");
    r.begin(1, "unchecked", Phase::Test).unwrap();
    r.report("unchecked", json!({"passed":0,"total":0}))
        .unwrap();
    assert_eq!(r.row()["testOutcome"], "untested");
    assert!(r.close(0, 0).is_err());
    r.test("ran");
    r.restart();
    r.f.repo.registry = Default::default();
    r.f.repo.registry.authorize(&r.f.repo.root).unwrap();
    assert!(r.close(2, 2).is_err());
    r.f.repo
        .registry
        .authorize_derived(r.f.path(), &r.f.repo.root)
        .unwrap();
    assert!(r.close(2, 2).is_err());
    r.review("new-review");
    r.test("new-test");
    assert_eq!(r.close(2, 2), Ok(Status::Done));
}

#[test]
fn exemption_is_derived_and_cannot_replace_missing_evidence() {
    use super::super::{Delivery, Exemption, Retry};
    let mut r = Run::new(CoordinatorAccess::Full);
    assert_eq!(r.row()["integrationExemption"], "independent_result");
    r.h.tasklists
        .edit(S, |l| l.tasks[0].flow = Some(Flow::new(Kind::Question)));
    assert_eq!(r.row()["integrationExemption"], "non_code");
    r.h.tasklists
        .edit(S, |l| l.tasks[0].flow = Some(Flow::new(Kind::RiskyFix)));
    r.parts();
    assert!(r.row()["integrationExemption"].is_null());
    for reason in [Exemption::NonCode, Exemption::IndependentOutputs] {
        assert_eq!(
            r.f.evidence()
                .done(&r.f.repo.registry, Delivery::Exempt(reason)),
            Err(Retry::Scope)
        );
    }
    r.h.tasklists.edit(S, |l| {
        let flow = l.tasks[0].flow.as_mut().unwrap();
        let mut json = json!(flow);
        json["combined"].as_object_mut().unwrap().remove("proof");
        *flow = serde_json::from_value(json).unwrap();
    });
    r.restart();
    r.f.merge();
    assert!(r.begin(1, "no-proof", Phase::Review).is_err());
    assert!(r.close(2, 2).is_err());
}

#[test]
fn old_base_without_either_part_must_not_close_through_host() {
    use crate::modules::workspace_state::task_list::WorkerEvent;
    let f = Fixture::new();
    let mut h = Workers::default();
    let s = "space";
    let l = &mut h.tasklists;
    for title in ["Combined", "api", "client"] {
        l.create(s, title, "", 1).unwrap();
    }
    l.edit(s, |list| {
        list.tasks[0].flow = Some(Flow::new(Kind::RiskyFix));
        list.tasks[1].parent_task = Some(1);
        list.tasks[2].parent_task = Some(1);
    });
    for (id, run, phase, checkout) in [
        (2, "oak", Phase::Execute, &f.api),
        (3, "elm", Phase::Execute, &f.client),
        (1, "ash", Phase::Review, &f.integration),
        (1, "fir", Phase::Test, &f.integration),
    ] {
        let member = Member {
            task: Some(id),
            phase: Some(phase),
            ..Default::default()
        };
        l.start_member((s, id), run, &member, run, false, Some(checkout))
            .unwrap();
        let mut live = crate::modules::workspace_state::worker_host::tests::live(s);
        live.talk.checkout = Some(checkout.clone());
        h.live.insert(run.into(), live);
        l.emit(
            s,
            id,
            WorkerEvent::ReportedDone { run: run.into() },
            true,
            5,
        )
        .unwrap();
        if id > 1 {
            l.agent_update(
                s,
                None,
                id,
                l.task(s, id).unwrap().revision,
                Change {
                    status: Some(Status::Done),
                    ..Default::default()
                },
                Default::default(),
                6,
            )
            .unwrap();
        }
    }
    let old = l.task(s, 1).unwrap();
    let args = json!({"summary":{"done":"All","parts":["API","Client"],"files":["api","client"],"passed":2,"total":2,"unchecked":"none"}});
    let change = Change {
        status: Some(Status::Done),
        note: Some("All".into()),
        flow: list::flow::merge(old, &args).unwrap(),
        ..Default::default()
    };
    let done = l.agent_update_detail(s, None, 1, old.revision, change, Default::default(), 8);
    assert_eq!(
        f.git(&["rev-parse", "HEAD"]).trim(),
        f.integration.base.as_deref().unwrap()
    );
    eprintln!(
        "old base in integration, two worktrees, agent_update_detail success={}, status={:?}",
        done.is_ok(),
        l.task(s, 1).unwrap().status
    );
    assert!(done.is_err());
}
