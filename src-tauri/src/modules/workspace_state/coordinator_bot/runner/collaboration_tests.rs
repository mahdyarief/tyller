use super::*;
use serde_json::json;

const FACT: &str = "ORCHID7921";
const PROMPT: &str = "Prepare export";

pub(super) fn capture(job: &Job, dir: &std::path::Path) {
    if !dir.join("collaboration").exists() {
        return;
    }
    fs::write(dir.join(format!("input-{}", job.key.turn)), &job.input).unwrap();
    if job.input != PROMPT || journal::chats::origin(&job.key.turn) != BASE {
        return;
    }
    let c = &job.context;
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    let mut args = tyller_control_protocol::bot::validate_task(
        "ask_owner",
        json!({
            "context":"Export ORCHID7921","question":"Settings ORCHID7921?",
            "questions":[
              {"id":"format","question":"Format?","choices":["PDF","CSV"],"multiple":true},
              {"id":"name","question":"Name ORCHID7921?","allowText":true}
            ]
        }),
    )
    .unwrap();
    args["requestId"] = json!("export-group");
    let once = || {
        journal::receipts::once(&c.workspace, &job.key, "ask_owner", &args, || {
            let mut list = task_list::load(&path).unwrap();
            let t = task_list::ask_owner(&mut list, &args, Default::default(), 2).unwrap();
            fs::write(&path, task_list::encode_list(&list).unwrap()).unwrap();
            Ok(json!({"task": t.id, "revision": t.revision, "question":args["question"]}))
        })
    };
    let first = once().unwrap();
    assert_eq!(once().unwrap()["task"], first["task"]);
}

fn memory_edit(f: &Arc<Fixture>, chat: &str, text: &str) {
    let c = f.context(false);
    let dir = journal::directory(&c.workspace, &c.space).unwrap();
    let revision = memory::Document::load(&dir, "index").unwrap().revision;
    call(
        f,
        chat,
        false,
        ChatAction::MemorySave {
            generation: 1,
            document: "index".into(),
            text: text.into(),
            revision,
        },
    )
    .unwrap();
}

#[test]
fn grouped_handoff_delivers_once_and_forget_filters_the_bound_turn_after_restart() {
    for full in [false, true] {
        let f = Fixture::new();
        for file in ["mcp", "chats", "collaboration"] {
            fs::write(f.dir.path().join(file), "").unwrap();
        }
        if full {
            for file in ["full", "terminal"] {
                fs::write(f.dir.path().join(file), "").unwrap();
            }
        }
        let dest = create(&f);
        let c = f.context(false);
        let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
        let source = sent(&f, BASE, false, "first", PROMPT);
        f.idle();
        let read = || {
            let list = task_list::load(&path).unwrap();
            let mut pending = list.tasks.into_iter().filter(|t| t.decision.is_some());
            let task = pending.next().unwrap();
            assert!(pending.next().is_none());
            task
        };
        let task = read();
        let revision = task.decision.unwrap().revision;
        let action = |part| {
            let req: ChatRequest = serde_json::from_value(json!({
                "spaceId":c.space.id,"activationEpoch":c.activation,"action":{
                "kind":"answerTask","task":task.id,"revision":task.revision,"text":"","close":false,"part":part}
            })).unwrap();
            super::super::super::super::validate(&req).unwrap();
            req.action
        };
        let name = || {
            action(
                json!({"id":"name","revision":revision,"selected":[],"text":"Ledger ORCHID7921"}),
            )
        };
        let format = || action(json!({"id":"format","revision":revision,"selected":["CSV","PDF"]}));
        let stale =
            action(json!({"id":"format","generation":7,"revision":revision,"selected":["CSV"]}));
        assert!(call(&f, BASE, false, stale).is_err());
        assert_eq!(read().decision.unwrap().remaining(), 2);
        assert!(call(&f, &dest, true, name()).is_err());
        assert!(matches!(
            call(&f, BASE, true, name()).unwrap(),
            ChatReply::Changed { .. }
        ));
        assert_eq!(read().decision.unwrap().remaining(), 1);
        assert_eq!(f.starts.load(SeqCst), 1);
        let second = sent(&f, &dest, true, "second", PROMPT);
        f.idle();
        assert_ne!(second, source);
        assert_eq!(snapshot(&f, &dest).state, Some(TurnState::Completed));
        memory_edit(&f, BASE, FACT);
        memory_edit(&f, BASE, "");
        let chats = snapshot(&f, BASE).chats.unwrap();
        call(
            &f,
            BASE,
            false,
            ChatAction::HandoffChat {
                revision: chats.revision,
                target: dest.clone(),
            },
        )
        .unwrap();
        reopen(&f);
        assert!(call(&f, BASE, true, format()).is_err());
        assert!(call(&f, &dest, true, name()).is_err());
        let ChatReply::Accepted { turn, request } = f.call(false, format()) else {
            panic!()
        };
        assert_eq!(request, format!("answer/{}/{revision}", task.id));
        f.idle();
        reopen(&f);
        assert!(call(&f, &dest, true, format()).is_err());
        assert_eq!(read().decision.unwrap().remaining(), 0);
        let target = snapshot(&f, &dest);
        let records: Vec<_> = target
            .page
            .records
            .iter()
            .filter(|r| {
                r.request.as_ref() == Some(&request) && matches!(r.item, ChatItem::User { .. })
            })
            .collect();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].turn.as_ref(), Some(&turn));
        assert_eq!(
            target
                .page
                .records
                .iter()
                .filter(|r| r.turn.as_ref() == Some(&turn)
                    && matches!(r.item, ChatItem::Assistant { .. }))
                .count(),
            1
        );
        assert!(
            matches!(&records[0].item,ChatItem::User{text,..} if text.contains("Ledger ORCHID7921"))
        );
        assert!(snapshot(&f, BASE)
            .page
            .records
            .iter()
            .all(|r| r.turn.as_ref() != Some(&turn)));
        let input = fs::read_to_string(f.dir.path().join(format!("input-{turn}"))).unwrap();
        for word in ["Ledger", "CSV", "PDF"] {
            assert_eq!(input.matches(word).count(), 1);
        }
        assert!(!input.contains(FACT));
        assert!(!fs::read_to_string(f.dir.path().join(&turn))
            .unwrap()
            .contains(FACT));
        assert_eq!(f.starts.load(SeqCst), 3);
    }
}
