use super::*;
use serde_json::{json, Value};
use task_list::{flow, Status, TaskList};

fn path(c: &Context) -> PathBuf {
    task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap()
}

fn open(c: &Context) -> Writer {
    Writer::open(c, journal::open(&c.workspace, &c.space).unwrap()).unwrap()
}

fn question(c: &Context, plan: bool) {
    let mut list = TaskList::new();
    let old = task_list::create(&mut list, "Release", "", 1).unwrap();
    let mut change = task_list::Change {
        note: Some("Check first".into()),
        ..Default::default()
    };
    if plan {
        let args = json!({"kind":"feature","plan":{"goal":"Export CSV","verify":"Open file","parts":[{"work":"Export","worker":"oak","files":"src"}]}});
        let mut next = flow::merge(&old, &args).unwrap().unwrap();
        change.ask = next.ask_for_plan(2);
        change.flow = Some(next);
        change.status = Some(Status::NeedsYou);
    } else {
        change
            .coordinator(&old, &json!({"question":"When?"}))
            .unwrap();
    }
    task_list::agent_update(&mut list, 1, 1, change, Default::default(), 2).unwrap();
    // A later update to the task keeps the same question.
    list.tasks[0].revision = 3;
    fs::write(path(c), task_list::encode_list(&list).unwrap()).unwrap();
}

fn action(data: Value) -> ChatAction {
    serde_json::from_value(data).unwrap()
}

#[test]
fn lost_answer_uses_question_revision_and_survives_one_winner_and_reopen() {
    for plan in [false, true] {
        let f = Fixture::new();
        let c = f.context(true);
        question(&c, plan);
        let name = if plan { "approval" } else { "answer" };
        let answer = || action(contract()[name].clone());
        let mut writer = open(&c);
        let (sent, _) = writer.apply(&*f, f.context(true), answer()).unwrap();
        let turn = check_receipt(sent, "answerReceipt");
        drop(writer);
        let mut w = open(&c);
        w.restore_jobs(&*f).unwrap();
        w.resume_answers(&*f).unwrap();
        let mut loser = contract()["answer"].clone();
        loser["text"] = json!("Next week");
        assert!(w.apply(&*f, f.context(false), action(loser)).is_err());
        assert!(w.apply(&*f, f.context(true), answer()).is_err());
        assert_eq!(w.queue.len(), 1);
        assert_eq!(w.queue[0].key.turn, turn);
        let saved = task_list::load(&path(&c)).unwrap().tasks.remove(0);
        assert_eq!(saved.revision, 4);
        assert_eq!(
            saved.decision.unwrap().answer.as_deref(),
            contract()[name]["text"].as_str()
        );
        if plan {
            assert_eq!(saved.flow.unwrap().plan.unwrap().approved, Some(true));
        }
    }
}

#[test]
fn explicit_plan_only_for_the_current_plan_without_attachments() {
    for plan in [true, false] {
        let f = Fixture::new();
        let c = f.context(false);
        question(&c, plan);
        let mut w = open(&c);
        let before = fs::read(path(&c)).unwrap();
        let invalid = if plan {
            vec![
                json!({"approvePlanRevision":null}),
                json!({"approvePlanRevision":3}),
                json!({"text":"Change the plan"}),
                json!({"images":["photo"]}),
                json!({"revision":2}),
                json!({"close":true}),
            ]
        } else {
            vec![json!({})]
        };
        for patch in invalid {
            let mut value = contract()["approval"].clone();
            value
                .as_object_mut()
                .unwrap()
                .extend(patch.as_object().unwrap().clone());
            assert!(w.apply(&*f, f.context(false), action(value)).is_err());
            assert!(w.queue.is_empty());
            assert_eq!(fs::read(path(&c)).unwrap(), before);
        }
    }
}

#[test]
fn full_requires_terminal_input_on_delivery_and_restart() {
    for name in ["approval", "comment"] {
        let f = Fixture::new();
        fs::write(f.dir.path().join("full"), "").unwrap();
        let c = f.context(true);
        question(&c, true);
        let mut w = open(&c);
        let before = fs::read(path(&c)).unwrap();
        let send = || action(contract()[name].clone());
        assert!(w.apply(&*f, f.context(true), send()).is_err());
        assert_eq!(fs::read(path(&c)).unwrap(), before);
        let terminal = f.dir.path().join("terminal");
        fs::write(&terminal, "").unwrap();
        w.apply(&*f, f.context(true), send()).unwrap();
        assert_eq!(w.queue.len(), 1);
        drop(w);
        fs::remove_file(terminal).unwrap();
        let mut w = open(&c);
        w.restore_jobs(&*f).unwrap();
        assert!(w.queue.is_empty());
        assert_eq!(
            w.journal.snapshot(c.activation).unwrap().state,
            Some(TurnState::Cancelled)
        );
        assert_eq!(f.starts.load(SeqCst), 0);
    }
}
