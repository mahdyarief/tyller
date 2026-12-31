use super::super::super::task_list::{Change, WorkerView};
use super::super::tests::{host_view, live};
use super::*;
use coordinator_bot::ChatSnapshot;
fn turn_item(place: &Place, snapshot: &ChatSnapshot) -> Option<WorkItem> {
    chat_item(place, "base", &snapshot.page.records)
}

fn place() -> Place {
    Place {
        id: "a".into(),
        name: "Alpha".into(),
        window: "main".into(),
        epoch: 5,
    }
}

fn host(titles: &[&str]) -> (Workers, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace.json");
    let mut host = Workers::default();
    let runs = super::super::super::team_store::tasks_path(&workspace, "a", "/root").unwrap();
    host.tasks.ensure("a", runs);
    let list = super::super::super::task_list::tasklist_path(&workspace, "a", "/root").unwrap();
    host.ensure_tasklist("a", list);
    let scope = SpaceScope::new("boot", "a", "sess").unwrap();
    for title in titles {
        host.add_task(&host_view(&scope), title, title, "").unwrap();
    }
    (host, dir)
}

fn set(host: &mut Workers, id: u32, status: Status) {
    let task = host.tasklists.task("a", id).unwrap();
    let (revision, change) = (
        task.revision,
        Change {
            status: Some(status),
            note: Some("note".into()),
            ..Default::default()
        },
    );
    host.tasklists
        .agent_update("a", 7, id, revision, change, WorkerView::default(), 9)
        .unwrap();
}

fn notices(host: &Workers) -> (Vec<(u32, String)>, WorkRead, Vec<u32>) {
    let scope = SpaceScope::new("boot", "a", "host").unwrap();
    let (read, bot) = host.notices(&host_view(&scope), &place()).unwrap();
    let rows = read
        .items
        .iter()
        .map(|item| (item.notice.task.unwrap(), item.notice.label.clone()))
        .collect();
    (rows, read, bot)
}

#[test]
fn tasks_tell_what_needs_the_person_and_what_finished_with_their_space() {
    let (mut host, _dir) = host(&["Ask", "End", "Drop", "Plan"]);
    set(&mut host, 1, Status::NeedsYou);
    set(&mut host, 2, Status::Done);
    set(&mut host, 3, Status::Canceled);
    let (rows, read, _) = notices(&host);
    let mut rows = rows;
    rows.sort();
    assert_eq!(
        rows,
        [
            (1, "Needs you".into()),
            (2, "Done".into()),
            (3, "Canceled".into())
        ]
    );
    let first = &read.items[0].notice;
    assert_eq!(
        (first.space_name.as_str(), first.activation_epoch),
        ("Alpha", 5)
    );
}

#[test]
fn a_pending_chat_proposal_asks_for_approval_in_the_bell() {
    use super::super::super::{coordinator_bot::SpaceKey, worker_roles::Team};
    let (mut host, _dir) = host(&["Task"]);
    assert!(notices(&host).0.is_empty());
    let key = SpaceKey {
        id: "a".into(),
        root: "/root".into(),
    };
    let mut chat = delegation::Board::new(Owner::Bot(key, 5), 5);
    let request = serde_json::json!({"requestId":"r","provider":"claude","name":"oak","brief":"Do it","task":1});
    let team = Team {
        mcp: true,
        ..Default::default()
    };
    chat.propose(&request, &team, &Default::default()).unwrap();
    host.bots.insert("a".into(), chat);
    assert_eq!(notices(&host).0, [(1, "Waiting for approval".into())]);
    // An earlier activation asks for nothing.
    let old = Place {
        epoch: 6,
        ..place()
    };
    assert!(host.chat_board("a", old.epoch).is_none());
}

#[test]
fn what_the_person_closed_and_steps_of_a_task_are_no_news() {
    let (host, _dir) = host(&["End"]);
    let mut task = host.tasklists.tasks("a")[0].clone();
    let item = |task: &ListTask| {
        task_item(
            task,
            None,
            row(&place(), Some(task.id), task.title.clone(), 1),
        )
    };
    task.status = Status::Done;
    task.set_by = SetBy::Person;
    assert!(item(&task).is_none());
    task.set_by = SetBy::Agent;
    assert_eq!(item(&task).unwrap().notice.label, "Done");
    task.parent_task = Some(9);
    assert!(item(&task).is_none());
}

#[test]
fn a_worker_names_its_terminal_and_a_second_failure_is_a_new_state() {
    let (mut host, _dir) = host(&["Work"]);
    let mut run = live("a");
    run.pane = 44;
    run.provider = "codex".into();
    host.live.insert("run".into(), run);
    let mut task = host.tasklists.tasks("a")[0].clone();
    task.runs = vec!["run".into()];
    let sign = |task: &ListTask| {
        let notice = row(&place(), Some(1), String::new(), 1);
        task_item(task, Some("failed"), notice).unwrap().sign
    };
    let first = sign(&task);
    task.runs.push("again".into());
    assert_ne!(first, sign(&task));
    let notice = row(&place(), Some(1), String::new(), 1);
    let failed = task_item(&task, Some("failed"), notice).unwrap().notice;
    // Someone has to continue it, so it counts with what needs the person.
    assert_eq!(
        (failed.kind, failed.group),
        (Kind::Error, NotificationGroup::Needs)
    );
}

#[test]
fn a_new_name_for_a_state_keeps_the_sign_of_a_saved_bell() {
    let (host, _dir) = host(&["Work"]);
    let task = &host.tasklists.tasks("a")[0];
    let told = |reason| {
        let item = task_item(task, Some(reason), row(&place(), Some(1), String::new(), 1)).unwrap();
        (item.notice.label, item.sign)
    };
    for (reason, label, sign) in [
        ("approval", "Waiting for approval", "Needs your approval:0:"),
        ("question", "Question", "Needs your answer:0:"),
        ("exited", "Worker ended", "Worker ended:0:"),
        ("quiet", "Quiet", "Worker is quiet:0:"),
    ] {
        assert_eq!(told(reason), (label.into(), sign.into()));
    }
}

#[test]
fn a_due_reminder_interrupts_once_and_leaves_a_question_its_own_words() {
    let (mut host, _dir) = host(&["Deploy"]);
    set(&mut host, 1, Status::Waiting);
    let task = &host.tasklists.tasks("a")[0];
    let told = |at| coordinator_bot::Told {
        task: 1,
        revision: task.revision,
        reason: "Check CI".into(),
        at,
    };
    let item = |attention, at| {
        let notice = row(&place(), Some(1), String::new(), 1);
        reminded(task, attention, notice, &told(at))
    };
    let first = item(None, 7);
    assert_eq!(
        (first.notice.kind, first.notice.group, first.weak),
        (Kind::Attention, NotificationGroup::Needs, false)
    );
    assert_eq!(first.notice.label, "Reminder");
    assert_eq!(first.notice.note, "Check CI");
    assert_eq!(first.sign, item(None, 7).sign, "a replay is no news");
    assert_ne!(first.sign, item(None, 8).sign, "a new reminder is");
    let asks = item(Some("question"), 7);
    assert_ne!(asks.notice.label, "Reminder");
    assert_ne!(asks.sign, first.sign);
}

fn snapshot(state: TurnState, request: &str, text: &str) -> ChatSnapshot {
    use super::super::super::coordinator_bot::{ChatChanged, ChatEngine, ChatPage, ChatRecord};
    let record = |seq, item| ChatRecord {
        version: 1,
        seq,
        timestamp_ms: 70 + seq,
        revision: seq,
        turn: Some("turn".into()),
        request: Some(request.into()),
        source: "you".into(),
        engine: ChatEngine::Codex,
        model: None,
        item,
    };
    ChatSnapshot {
        chats: None,
        image_support: None,
        change: ChatChanged {
            activation_epoch: 5,
            generation: 1,
            revision: 2,
            ..Default::default()
        },
        engine: ChatEngine::Codex,
        available: true,
        cli_only: None,
        can_assign: true,
        can_stop: true,
        active_turn: None,
        state: Some(state),
        read_only: false,
        storage_warning: false,
        page: ChatPage {
            records: vec![
                record(
                    1,
                    ChatItem::User {
                        images: Vec::new(),
                        text: text.into(),
                        fingerprint: String::new(),
                    },
                ),
                record(
                    2,
                    ChatItem::Turn {
                        context: None,
                        stats: None,
                        state,
                        reason: None,
                    },
                ),
            ],
            next_before: None,
        },
    }
}

#[test]
fn a_finished_turn_shows_the_first_words_of_the_request() {
    let long = format!("\n  {}\nmore", "é".repeat(100));
    let item = turn_item(&place(), &snapshot(TurnState::Completed, "r", &long)).unwrap();
    assert_eq!(item.notice.title, format!("{}…", "é".repeat(80)));
    assert_eq!(
        (item.notice.label.as_str(), item.notice.task),
        ("Replied", None)
    );
    assert_eq!(item.notice.provider.as_deref(), Some("codex"));
    assert_eq!(item.notice.at, 72);
    assert_eq!(item.notice.revision, 2);
    let reply = "> Replying to the earlier message from Coordinator:\n> Done\n\nNow deploy";
    let item = turn_item(
        &place(),
        &snapshot(TurnState::Completed, "reply/t/1/a", reply),
    );
    assert_eq!(item.unwrap().notice.title, "Now deploy");
    let own = turn_item(
        &place(),
        &snapshot(TurnState::Failed, "wake/1", "Internal text"),
    )
    .unwrap();
    assert_eq!(
        (own.notice.title.as_str(), own.notice.kind),
        ("Coordinator update", Kind::Error)
    );
    for state in [TurnState::Queued, TurnState::Running, TurnState::Cancelled] {
        assert!(turn_item(&place(), &snapshot(state, "r", "x")).is_none());
    }
}

#[test]
fn bell_plan_context_is_bound_to_the_current_approval_question() {
    use super::super::super::task_list::flow;
    use serde_json::{json, Value};
    let contract: Value = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../web/src/features/orchestration/tests/fixtures/work.json"
    )))
    .unwrap();
    let (host, _dir) = host(&["Release"]);
    let mut task = host.tasklists.tasks("a")[0].clone();
    task.status = Status::NeedsYou;
    task.created_at = 1;
    task.revision = 3;
    task.done_means = Some("All rows present".into());
    let args = json!({"kind":"feature","plan":{"goal":"Export CSV","verify":"Open file","parts":[{"work":"Export","worker":"oak","files":"src"}]}});
    let mut flow = flow::merge(&task, &args).unwrap().unwrap();
    task.decision = flow.ask_for_plan(2);
    task.flow = Some(flow);
    let question = |task: &ListTask| {
        let notice = row(&place(), Some(1), task.title.clone(), 1);
        let item = task_item(task, Some("question"), notice).unwrap();
        json!(item.notice.question)
    };
    assert_eq!(question(&task), contract["planQuestion"]);
    task.decision.as_mut().unwrap().revision = 3;
    let unrelated = question(&task);
    assert_eq!(unrelated["choices"], contract["planQuestion"]["choices"]);
    assert!(unrelated.get("approval").is_none());
    task.decision.as_mut().unwrap().answer = Some("Wait".into());
    assert!(question(&task).is_null());
}

#[test]
fn grouped_question_has_one_target_with_remaining_count_and_no_cached_choices() {
    use serde_json::json;
    let (mut host, _dir) = host(&["Export"]);
    let args = json!({"task":1,"context":"Export","question":"Options?","questions":[
        {"id":"a","question":"Format?","choices":["PDF","CSV"]},
        {"id":"b","question":"Name?","allowText":true}
    ]});
    let task = host
        .tasklists
        .ask_owner("a", &args, Default::default(), 1)
        .unwrap();
    let (rows, read, _) = notices(&host);
    assert_eq!(rows, [(task.id, "2 questions left".into())]);
    let notice = &read.items[0].notice;
    assert_eq!(notice.question_revision(), Some(task.revision));
    let question = notice.question.as_ref().unwrap();
    assert!(question.choices.is_empty() && question.remaining == Some(2));
    assert_eq!(notice.group, NotificationGroup::Needs);
}

#[test]
fn two_replies_keep_distinct_keys_even_after_moving_to_one_destination() {
    let side = "a".repeat(32);
    let base = snapshot(TurnState::Completed, "one", "Same");
    let mut second = snapshot(TurnState::AwaitingApproval, "two", "Same");
    for row in &mut second.page.records {
        row.turn = Some(format!("{side}.{}", "b".repeat(32)));
        row.seq += 3;
    }
    let a = chat_item(&place(), &side, &base.page.records)
        .unwrap()
        .notice;
    let b = chat_item(&place(), &side, &second.page.records)
        .unwrap()
        .notice;
    assert_eq!(a.title, b.title);
    assert_eq!(a.id, "chat:a");
    assert_ne!(a.id, b.id);
    assert_eq!(a.chat_id, b.chat_id);
    assert_eq!((a.revision, b.revision), (2, 5));
    assert_eq!(b.kind, Kind::Attention);
}
