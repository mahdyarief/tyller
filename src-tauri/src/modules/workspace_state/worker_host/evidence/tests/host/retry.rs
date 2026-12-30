use super::*;

impl Run {
    fn phase(&self, expected: Option<&str>) {
        let root = self.h.tasklists.task(S, 1).unwrap();
        let panel = host::tasks::task_json(root, None, false);
        let agent = host::tasks::task_json(root, None, true);
        assert_eq!(agent["phase"], json!(expected), "{panel}");
        let next = host::next_move::describe(root, None, None, 1);
        assert_eq!(next.text["phase"], agent["phase"]);
        let attempt = host::tasks::Attempts {
            seen: Default::default(),
            live: &self.h.live,
            finished: &[],
        }
        .describe(root);
        assert_eq!(attempt["phase"], agent["phase"]);
        if expected == Some("execute")
            && agent["combinedParts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|part| part["commit"].is_null())
        {
            assert_eq!(attempt["missing"], "current_part_commits");
            assert_eq!(attempt["next"], "coordinator");
        } else {
            assert_ne!(attempt["missing"], "current_part_commits");
        }
        if root.flow.as_ref().is_some_and(|f| f.awaiting_integration()) {
            assert_eq!(attempt["missing"], "integration");
        }
        let phases = panel["phases"].as_array().unwrap();
        let mut done = true;
        for step in phases {
            let current = step["name"].as_str() == expected;
            done &= !current;
            assert_eq!(step["now"], current, "{panel}");
            assert_eq!(step["done"], done, "{panel}");
        }
    }

    fn approve(&mut self, verify: &str) {
        self.team.plan_first = true;
        let lists = &mut self.h.tasklists;
        let old = lists.task(S, 1).unwrap();
        let args = json!({"kind":"feature","plan":{"goal":"Compatible endpoints","parts":[
            {"work":"Serve","worker":"api-1","files":"api"},
            {"work":"Call","worker":"client-1","files":"client"}
        ],"verify":verify}});
        let mut flow = flow::merge(old, &args).unwrap().unwrap();
        let question = flow.ask_for_plan(old.revision + 1).unwrap();
        let change = Change {
            flow: Some(flow),
            ask: Some(question),
            status: Some(Status::NeedsYou),
            note: Some("Approve the plan".into()),
            ..Default::default()
        };
        let saved = lists
            .agent_update_detail(S, None, 1, old.revision, change, Default::default(), 50)
            .unwrap();
        assert!(saved.pending());
        lists.edit(S, |l| {
            list::approve_plan(l, 1, saved.revision, 51).unwrap();
        });
        assert_eq!(self.row()["plan"]["approved"], true);
    }
}

#[test]
fn investigation_retry_while_another_part_is_running() {
    let mut r = Run::new(CoordinatorAccess::Full);
    r.h.tasklists.edit(S, |l| {
        let root = &mut l.tasks[0];
        root.flow = None;
        root.flow = flow::merge(root, &json!({"kind":"fix","testPolicy":"investigation"})).unwrap();
    });
    for part in [&mut r.f.api, &mut r.f.client] {
        part.base = Some(
            crate::modules::git::testutil::git_in(Path::new(&part.path), &["rev-parse", "HEAD"])
                .trim()
                .into(),
        );
    }
    r.begin(2, "audit", Phase::Execute).unwrap();
    r.begin(3, "other", Phase::Execute).unwrap();
    let receipt = r.report("audit", json!({})).unwrap();
    let seq = r.h.report_seq;
    assert_eq!(receipt["final"], true);
    for reload in [false, true] {
        if reload {
            let live = std::mem::take(&mut r.h.live);
            let path = r.f._home.path().join("reloaded.json");
            let bytes = list::encode_list(r.h.tasklists.list(S).unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            r.h = Workers::default();
            r.h.live = live;
            r.h.report_seq = seq;
            r.h.ensure_tasklist(S, path);
        }
        let before = r.h.tasklists.list(S).unwrap().clone();
        assert_eq!(r.report("audit", json!({})), Ok(receipt.clone()));
        assert!(r.report("audit", json!({"unchecked":"different"})).is_err());
        assert_eq!(r.h.report_seq, seq);
        assert_eq!(r.h.tasklists.list(S).unwrap(), &before);
        assert_eq!(r.row()["phase"], "execute");
    }
    let path = Path::new(&r.f.api.path);
    assert!(r.f.repo.registry.revoke_derived(path));
    assert!(r.report("audit", json!({})).is_err());
    r.f.repo
        .registry
        .authorize_derived(Path::new(&r.f.api.path), &r.f.repo.root)
        .unwrap();
    assert_eq!(r.report("audit", json!({})), Ok(receipt));
    assert_eq!(r.h.report_seq, seq);
    r.begin(2, "replacement", Phase::Execute).unwrap();
    assert!(r.report("audit", json!({})).is_err());
    r.report("replacement", json!({})).unwrap();
    r.close_part(2);
    r.report("other", json!({})).unwrap();
    r.close_part(3);
    assert!(r.row()["combined"].is_null());
    r.restart();
    assert_eq!(r.close(1, 2), Ok(Status::Done));
    assert_eq!(r.row()["testOutcome"], "failed");
}

#[test]
fn reapproved_plan_shows_execute_until_current_parts_are_ready() {
    let mut r = Run::new(CoordinatorAccess::Limited);
    r.approve("Test");
    r.parts();
    r.f.merge();
    r.review("old-review");
    r.approve("Test both versions");
    r.phase(Some("execute"));
    assert!(r.report("api-1", json!({})).is_err());
    r.restart();
    r.phase(Some("execute"));
    assert!(r.begin(1, "early", Phase::Review).is_err());
    assert!(r.row()["combinedParts"][0]["commit"].is_null());
    assert!(r.row()["combinedParts"][1]["commit"].is_null());
    r.part(2, "api-2");
    r.phase(Some("execute"));
    assert!(r.row()["combinedParts"][0]["commit"].is_string());
    assert!(r.row()["combinedParts"][1]["commit"].is_null());
    commit(Path::new(&r.f.client.path), "client", "2,1");
    r.part(3, "client-2");
    r.phase(Some("execute"));
    assert!(r.begin(1, "before-integration", Phase::Review).is_err());
    r.begin(1, "integrate", Phase::Execute).unwrap();
    r.phase(Some("execute"));
    r.f.git(&["merge", "--no-edit", "client-work"]);
    r.report("integrate", json!({})).unwrap();
    r.phase(Some("review"));
    r.review("fresh-review");
    r.phase(Some("test"));
    r.test("fresh-test");
    assert_eq!(r.close(2, 2), Ok(Status::Done));
    r.phase(None);
}
