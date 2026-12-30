use super::*;

fn say(w: &mut Writer, h: &Arc<Fake>, c: Context, text: &str) -> Result<(ChatReply, bool), String> {
    let ask = Instruction {
        task: 5,
        request: format!("say-{text}"),
        text: text.into(),
        generation: w.change.generation,
    };
    w.apply(&**h, c, ChatAction::InstructTask(ask))
}
/// The message the host records when a working worker gets it.
fn told(w: &mut Writer, c: &Context, text: &str) {
    let mut inbox = events::Inbox::default();
    inbox.push("run", Some(5), format!("{OWNER}{text}"));
    let owner = Owner::Bot(c.space.clone(), c.activation);
    let batch = inbox.take(&c.workspace, &owner).unwrap();
    batch.append(&mut *w.journal).unwrap();
}
fn me(c: &Context, w: &Writer) -> Context {
    Principal::from(c).context(w)
}
fn device(w: &Writer) -> Context {
    Principal::Device("phone".into(), 1).context(w)
}

#[test]
fn a_message_to_a_working_worker_waits_for_its_report() {
    for grouped in [false, true] {
        let (_dir, c, mut w, h) = setup(grouped);
        task(&h, 1, 0);
        hire(&c, "run");
        told(&mut w, &c, "commit · done · \"now\"");
        pass(&mut w, &h);
        assert!(w.queue.is_empty(), "{grouped}");
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        let input = &w.queue[0].input;
        assert!(input.contains(r#"oldest first: ["commit · done · \"now\""]"#));
        assert!(input.contains("the latest owner messages"));
    }
}

#[test]
fn an_instruction_after_a_settled_report_wakes_one_charged_review() {
    for grouped in [false, true] {
        let (_dir, c, mut w, h) = setup(grouped);
        task(&h, 1, 0);
        told(&mut w, &c, "old wish");
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        turn(
            &mut w,
            &c,
            Some(("task_update", json!({"task":5,"status":"done"}))),
            TurnState::Completed,
        );
        assert_eq!(pending(&w), 0);
        let who = me(&c, &w);
        say(&mut w, &h, who, "commit and push").unwrap();
        assert!(w.wake.follow.status().pending[0].waiting);
        let spent = w.wake.spent.len();
        // A restart before the review keeps the message.
        drop(w);
        let mut w = open(&c);
        pass(&mut w, &h);
        let job = &w.queue[0];
        assert!(job.automatic);
        assert!(job.input.contains(r#"oldest first: ["commit and push"]"#));
        if !grouped {
            assert!(job.input.contains("· done · example"));
        }
        turn(
            &mut w,
            &c,
            Some(("ask_owner", json!({"task":5,"question":"q"}))),
            TurnState::Completed,
        );
        assert_eq!((pending(&w), w.wake.spent.len()), (0, spent + 1));
        pass(&mut w, &h);
        assert!(w.queue.is_empty());
    }
}

#[test]
fn an_instruction_during_a_review_is_not_settled_by_it() {
    for (tool, end) in [
        (
            Some(("task_update", json!({"task":5,"status":"done"}))),
            TurnState::Completed,
        ),
        (None, TurnState::Cancelled),
    ] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        let who = me(&c, &w);
        say(&mut w, &h, who, "also push").unwrap();
        assert!(!w.queue[0].input.contains("also push"));
        turn(&mut w, &c, tool, end);
        assert_eq!(pending(&w), 1);
        pass(&mut w, &h);
        assert!(w.queue[0].input.contains("also push"));
    }
}

#[test]
fn limits_and_the_switch_keep_an_instruction_for_a_click() {
    for (reason, text) in [("budget", "limit"), ("off", "were off")] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        turn(&mut w, &c, None, TurnState::Completed);
        if reason == "budget" {
            w.wake.spent = vec![now(); 12];
        } else {
            w.configure_follow(false).unwrap();
        }
        let who = me(&c, &w);
        say(&mut w, &h, who, "push").unwrap();
        pass(&mut w, &h);
        assert!(w.queue.is_empty());
        let open = w.wake.follow.status().pending.pop().unwrap();
        assert!(open.reason.unwrap().contains(text), "{reason}");
        let who = me(&c, &w);
        w.continue_worker(&*h, who, 5, open.seq).unwrap();
        assert!(w.queue[0].input.contains(r#"["push"]"#));
    }
}

#[test]
fn an_instruction_reviews_with_the_rights_of_its_sender() {
    for typing in [false, true] {
        let (_dir, c, mut w, h) = setup(false);
        task(&h, 1, 0);
        event(&mut w, &c, "done", true);
        pass(&mut w, &h);
        turn(&mut w, &c, None, TurnState::Completed);
        if typing {
            h.typing.lock().unwrap().push("phone".into());
        }
        let phone = device(&w);
        say(&mut w, &h, phone, "push").unwrap();
        pass(&mut w, &h);
        assert_eq!(w.queue.len(), usize::from(typing));
        if typing {
            assert!(matches!(w.queue[0].context.caller, Caller::Browser(_)));
        }
    }
}

#[test]
fn a_task_without_a_review_gets_an_ordinary_turn_of_the_sender() {
    for case in ["no report", "stopped", "another owner"] {
        let (_dir, c, mut w, h) = setup(case == "another owner");
        task(&h, 1, 0);
        if case != "no report" {
            event(&mut w, &c, "done", true);
            pass(&mut w, &h);
            turn(&mut w, &c, None, TurnState::Completed);
        }
        if case == "stopped" {
            delegation::stopped(&c.workspace, c.space.clone(), c.activation, "run").unwrap();
        }
        let by = Principal::from(&if case == "another owner" {
            device(&w)
        } else {
            me(&c, &w)
        });
        let who = by.context(&w);
        say(&mut w, &h, who, "push").unwrap();
        let job = &w.queue[0];
        assert!(!job.automatic && job.review.is_none(), "{case}");
        assert_eq!(job.input, "Task #5 (\"Test\"): push");
        assert!(Principal::from(&job.context) == by);
        h.tasks.lock().unwrap().clear();
        let who = by.context(&w);
        assert!(say(&mut w, &h, who, "closed").is_err());
    }
}

#[test]
fn only_a_whole_instruction_from_someone_who_may_assign_is_taken() {
    use crate::modules::workspace_state::coordinator_bot::{permitted, validate};
    let ask = |task, request: &str, text: String| {
        ChatAction::InstructTask(Instruction {
            task,
            request: request.into(),
            text,
            generation: 0,
        })
    };
    for (action, ok) in [
        (ask(5, "one", "報".repeat(2000)), true),
        (ask(5, "one", "x".repeat(6001)), false),
        (ask(5, "one", " ".into()), false),
        (ask(0, "one", "push".into()), false),
        (ask(5, "wake/one", "push".into()), false),
    ] {
        let request = ChatRequest {
            chat_id: None,
            space_id: "s".into(),
            activation_epoch: 1,
            action,
        };
        assert_eq!(validate(&request).is_ok(), ok);
    }
    for assign in [false, true] {
        let grant = OrchestrationGrant {
            view: true,
            assign,
            ..Default::default()
        };
        assert_eq!(permitted(&grant, &ask(5, "one", "push".into())), assign);
    }
}

#[test]
fn a_review_saved_by_an_older_version_still_starts() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "done", true);
    pass(&mut w, &h);
    turn(&mut w, &c, None, TurnState::Completed);
    drop(w);
    let file = path(&c.workspace, &c.space).unwrap();
    let mut saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let review = saved["follow"]["tasks"]["5"].as_object_mut().unwrap();
    for new in ["report", "heard", "asked", "by"] {
        assert!(review.remove(new).is_some());
    }
    std::fs::write(&file, saved.to_string()).unwrap();
    let mut w = open(&c);
    let (seq, who) = (w.wake.follow.status().pending[0].seq, me(&c, &w));
    w.continue_worker(&*h, who, 5, seq).unwrap();
    assert!(w.queue[0].input.contains("· done · example"));
}

#[test]
fn a_report_that_came_before_an_instruction_is_still_reviewed_with_it() {
    let (_dir, c, mut w, h) = setup(false);
    task(&h, 1, 0);
    event(&mut w, &c, "question", true);
    pass(&mut w, &h);
    event(&mut w, &c, "failed", false);
    let who = me(&c, &w);
    say(&mut w, &h, who, "push").unwrap();
    turn(&mut w, &c, None, TurnState::Completed);
    pass(&mut w, &h);
    let input = &w.queue[0].input;
    assert!(input.contains("· failed · example") && input.contains(r#"["push"]"#));
    turn(
        &mut w,
        &c,
        Some(("task_update", json!({"task":5,"status":"done"}))),
        TurnState::Completed,
    );
    assert_eq!(pending(&w), 0);
}
