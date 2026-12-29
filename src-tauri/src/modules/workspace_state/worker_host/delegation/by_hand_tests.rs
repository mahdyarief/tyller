use super::super::super::super::coordinator_bot::SpaceKey;
use super::super::super::tests::{host_view, live};
use super::*;

const ROOT: &str = "/root";

fn settings() -> Settings {
    let program = std::env::current_exe().unwrap();
    let mut settings = Settings::default();
    let patch = json!({"cliAgents":{"stored":{"overrides":{
        "pi":{"command":format!("'{}'", program.display()),"brief":{"kind":"manual"}},
        "codex":{"command":format!("'{}'", program.display())}
    }}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    settings
}

fn owner() -> Owner {
    let key = SpaceKey {
        id: "s".into(),
        root: ROOT.into(),
    };
    Owner::Bot(key, 5)
}

/// A fake manual worker whose prompt was not pasted yet, on its own task.
fn waiting() -> (Workers, u32) {
    let mut host = Workers::default();
    let mut run = live("s");
    run.provider = "pi".into();
    run.role = None;
    run.coordinator = Some(owner());
    run.paste = Some("Old prompt".into());
    host.live.insert("r".into(), run);
    host.bots.insert("s".into(), Board::new(owner(), 5));
    let task = host
        .tasklists
        .create_with_criteria("s", "Check the page", "", "Three findings", 1)
        .unwrap();
    host.tasklists
        .start_run("s", Some(task.id), "r", "Check the page", false, 2)
        .unwrap();
    (host, task.id)
}

fn ask(host: &mut Workers, op: &str, args: Value) -> Option<Value> {
    let team = Team {
        mcp: true,
        ..Default::default()
    };
    let at = Again {
        space: "s",
        root: ROOT,
        epoch: 5,
        owner: &owner(),
        team: &team,
        settings: &settings(),
        cli: Some("/opt/tyller"),
    };
    again(&at, op, &args, &mut host.live, &host.tasklists, |_| true).unwrap()
}

#[test]
fn a_second_assignment_replaces_the_prompt_that_was_not_pasted() {
    let (mut host, task) = waiting();
    let spawn =
        json!({"name":"other","provider":"pi","task":task,"brief":"Shorter","requestId":"2"});
    let reply = ask(&mut host, "agent_spawn", spawn).unwrap();
    assert_eq!(reply["status"], "waiting_paste");
    assert_eq!(
        (&reply["name"], &reply["task"]),
        (&json!("tab"), &json!(task))
    );
    let prompt = reply["prompt"].as_str().unwrap();
    assert!(prompt.starts_with("Shorter\n\nDone means: Three findings"));
    assert!(prompt.contains("task report --message"), "{prompt}");
    assert!(!prompt.contains("Old prompt"));
    assert_eq!(host.live["r"].paste.as_deref(), Some(prompt));
    assert_eq!(host.live.len(), 1);

    let assign = json!({"name":"tab","brief":"Once more","requestId":"3"});
    let reply = ask(&mut host, "agent_assign", assign.clone()).unwrap();
    assert!(reply["prompt"].as_str().unwrap().starts_with("Once more"));

    // Other work, another agent and a prompt that was pasted go the usual way.
    let other = |change: Value| {
        let mut args = json!({"name":"x","provider":"pi","task":task,"brief":"b","requestId":"4"});
        args.as_object_mut()
            .unwrap()
            .extend(change.as_object().unwrap().clone());
        args
    };
    for change in [json!({"provider":"codex"}), json!({"task":task + 1})] {
        assert!(ask(&mut host, "agent_spawn", other(change)).is_none());
    }
    host.live.get_mut("r").unwrap().hand_over();
    assert!(ask(&mut host, "agent_assign", assign).is_none());
}

#[test]
fn only_a_prompt_the_person_pastes_says_what_done_means() {
    let settings = settings();
    let brief = |provider: &str, args: Value, stored| {
        let mut args = args;
        add_done_means(&mut args, provider, &settings, stored);
        args["brief"].as_str().unwrap().to_owned()
    };
    let given = json!({"brief":"Do it","doneMeans":"Tests pass"});
    assert_eq!(
        brief("pi", given.clone(), Some("Old")),
        "Do it\n\nDone means: Tests pass"
    );
    assert_eq!(brief("codex", given, None), "Do it");
    assert_eq!(brief("pi", json!({"brief":"Do it"}), None), "Do it");
}

#[test]
fn the_owner_reports_for_a_worker_that_cannot() {
    use super::super::super::super::task_list::{Status, REVIEW_NOTE};
    let (mut host, task) = waiting();
    let scope = SpaceScope::new("boot", "s", "sess").unwrap();
    let mut view = host_view(&scope);
    view.permissions = Permissions::none().allow(Permission::Assign);
    let meta: SpaceMeta = {
        let mut model = Workspace::new();
        model
            .apply(
                tyller_state::workspace::WorkspaceCommand::CreateSpace {
                    name: "A".into(),
                    root: Some(ROOT.into()),
                    env: Default::default(),
                },
                1.0,
            )
            .unwrap();
        let mut meta = model.spaces()[0].meta.clone();
        meta.id = "s".into();
        let mut pref = meta.orchestration.unwrap_or_default();
        pref.activation_epoch = 5;
        meta.orchestration = Some(pref);
        meta
    };
    let action = |revision| Action::MarkReported {
        run_id: "r".into(),
        revision,
    };
    let row = host.snapshot(&view)["runs"][0].clone();
    assert_eq!(
        (&row["status"], &row["canReport"]),
        (&json!("waiting_paste"), &json!(true))
    );
    assert!(host.settle_by_hand(&view, &meta, &action(9)).is_err());

    let denied = HostView {
        permissions: Permissions::none(),
        ..host_view(&scope)
    };
    assert!(host.settle_by_hand(&denied, &meta, &action(4)).is_err());

    host.live.get_mut("r").unwrap().hand_over();
    host.settle_by_hand(&view, &meta, &action(4)).unwrap();
    let run = &host.live["r"];
    assert_eq!(run.report_state.as_deref(), Some("done"));
    assert_eq!(run.report.as_deref(), Some(REPORTED));
    let listed = host.tasklists.task("s", task).unwrap();
    assert_eq!(
        (listed.status, listed.note.as_str()),
        (Status::Waiting, REVIEW_NOTE)
    );
    // The chat gets the same event as from a worker's own report.
    let dir = tempfile::tempdir().unwrap();
    let board = host.bots.get_mut("s").unwrap();
    assert!(board.events.take(dir.path(), &owner()).is_some());

    let row = host.snapshot(&view)["runs"][0].clone();
    assert!(row.get("canReport").is_none());
    assert!(
        host.settle_by_hand(&view, &meta, &action(4)).is_err(),
        "once"
    );
}

#[test]
fn a_worker_that_tyller_gives_its_task_reports_itself() {
    let mut run = live("s");
    assert!(!run.can_mark_reported() && run.to_paste().is_none());
    run.paste = Some("p".into());
    run.paste_state = Some("typing");
    assert!(!run.can_mark_reported() && run.to_paste().is_none());
    run.paste_state = Some("not_ready");
    assert!(run.can_mark_reported() && run.to_paste().is_some());
    run.hidden = true;
    assert!(!run.can_mark_reported());
}

#[test]
fn a_closed_tab_before_the_paste_is_no_failure() {
    let (mut host, task) = waiting();
    host.live.get_mut("r").unwrap().seen_freebuff = true;
    host.retire("r");
    let listed = host.tasklists.task("s", task).unwrap();
    assert!(listed
        .note
        .starts_with("Its terminal closed before the prompt was pasted."));
    assert_eq!(host.tasks.finished("s")[0].state, "ended");
}
