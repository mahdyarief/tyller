//! Another agent, a Space that was off or gone, and other rights: what was owed
//! before is owed after, and no old command runs again.
use super::next_move::Kit;
use super::*;
use crate::modules::workspace_state::task_list::{self, Status};

/// The Space was off and is on again. `restart`: Tyller too.
fn reopen(k: &mut Kit, restart: bool) {
    k.c.activation += 1;
    if restart {
        k.restart();
        return;
    }
    let c = Context {
        workspace: k.c.workspace.clone(),
        activation: k.c.activation,
        space: k.c.space.clone(),
        caller: Caller::Desktop("main".into()),
    };
    k.w.apply(&*k.h, c, ChatAction::Snapshot {}).unwrap();
}

/// One turn with a new id, then one question, and nothing more.
fn one_check(k: &mut Kit, id: u32, old: &[String]) {
    k.settle();
    assert_eq!(k.checks(), [id]);
    assert_eq!(k.w.queue.len(), 1);
    assert!(!old.contains(&k.w.queue[0].key.turn));
    assert_eq!(k.w.queue[0].key.activation, k.c.activation);
    k.end_turn(None, TurnState::Completed);
    for _ in 0..3 {
        k.look(3600);
    }
    assert!(k.w.queue.is_empty() && k.asked(id).is_some());
}

#[test]
fn a_check_that_switching_off_cut_is_made_once_more_and_never_replayed() {
    for restart in [false, true] {
        for running in [false, true] {
            let mut k = Kit::new(false);
            let id = k.task(Status::InProgress, "");
            k.settle();
            let old = k.w.queue[0].key.turn.clone();
            if running {
                k.w.queue.clear();
                k.w.state(&old, TurnState::Running, None).unwrap();
                k.w.state(&old, TurnState::Cancelled, None).unwrap();
            }
            reopen(&mut k, restart);
            assert!(k.w.queue.is_empty(), "{restart} {running}");
            one_check(&mut k, id, &[old]);
        }
    }
}

fn say(k: &mut Kit, id: u32, text: &str, comment: bool) {
    let at = k.at * 1000;
    let (revision, question) = k.h.on_board(|b| {
        let revision = b.list.task(id).unwrap().revision;
        if comment {
            task_list::comment(&mut b.list, id, "note", text, 0, at).unwrap();
            return (revision, 0);
        }
        task_list::ask_idle(&mut b.list, id, revision, "Which format?", at).unwrap();
        let task = b.list.task(id).unwrap().clone();
        task_list::answer(&mut b.list, id, task.revision, text, false, at).unwrap();
        (task.revision + 1, task.decision.unwrap().revision)
    });
    // Tyller ended between the save and the turn.
    k.w.wake.answers.push(answers::Pending {
        by: Principal::from(&k.c),
        task: id,
        revision,
        question,
        generation: k.w.change.generation,
        text: text.into(),
        images: vec![],
        comment: comment.then(|| "note".into()),
        turn: None,
        told: false,
    });
    k.w.wake.save(&k.w).unwrap();
}

#[test]
fn words_of_the_owner_that_no_turn_got_are_in_the_next_check() {
    for restart in [false, true] {
        for comment in [false, true] {
            let mut k = Kit::new(false);
            // Something outside moves it, but the owner's words are newer.
            let id = k.task(Status::Waiting, "The shop confirms the order");
            say(&mut k, id, "Use CSV", comment);
            reopen(&mut k, restart);
            assert!(k.w.wake.answers.is_empty() && k.w.queue.is_empty());
            k.look(0);
            k.look(21);
            assert_eq!(k.checks(), [id], "{restart} {comment}");
            assert!(k.w.queue[0].input.contains("Use CSV"));
            let turn = k.w.queue[0].key.turn.clone();
            k.w.state(&turn, TurnState::Running, None).unwrap();
            assert!(!serde_json::to_string(&k.w.wake)
                .unwrap()
                .contains("unheard"));
        }
    }
}

#[test]
fn another_agent_gets_what_the_one_before_left() {
    for old_words in [false, true] {
        let mut k = Kit::new(false);
        let id = k.task(Status::InProgress, "");
        if old_words {
            say(&mut k, id, "Use CSV", false);
        }
        k.look(0);
        let generation = k.w.change.generation;
        let switched = ChatItem::EngineChanged {
            effort: None,
            generation: generation + 1,
            handover: None,
        };
        k.w.append(None, switched, Durability::Sync).unwrap();
        k.restart();
        assert_eq!(k.w.change.generation, generation + 1);
        assert!(k.w.queue.is_empty() && k.w.wake.answers.is_empty());
        k.settle();
        assert_eq!(k.checks(), [id]);
        assert_eq!(k.w.queue[0].key.generation, generation + 1);
        assert_eq!(k.w.queue[0].input.contains("Use CSV"), old_words);
        // A command of the old generation is refused and changes nothing.
        let stale = ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            generation,
            request: "late".into(),
            text: "go on".into(),
        };
        let person = Principal::from(&k.c).context(&k.w);
        assert!(k.w.apply(&*k.h, person, stale).is_err());
        assert_eq!(k.w.queue.len(), 1);
    }
}

#[test]
fn a_removed_space_starts_and_asks_nothing() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.settle();
    k.w.queue.clear();
    k.h.on_board(|b| b.closed = true);
    let before = k.get(id);
    k.restart();
    for _ in 0..3 {
        k.look(86400);
    }
    assert!(k.w.queue.is_empty() && k.w.wake.moves.due().is_none());
    assert_eq!(k.get(id), before);
}

#[test]
fn rights_that_are_gone_when_it_opens_again_are_one_question() {
    for restart in [false, true] {
        let mut k = Kit::new(true);
        let id = k.task(Status::InProgress, "");
        k.settle();
        k.h.manage_revoked.store(true, SeqCst);
        reopen(&mut k, restart);
        k.settle();
        let question = k.asked(id).unwrap();
        assert!(question.contains("no permission"), "{question}");
        let asked = k.get(id);
        for _ in 0..3 {
            k.look(86400);
        }
        assert!(k.w.queue.is_empty() && k.h.starts.load(SeqCst) == 0);
        assert_eq!(k.get(id), asked, "asked once");
    }
}

#[test]
fn a_report_from_before_is_the_evidence_of_the_check() {
    let mut k = Kit::new(false);
    let id = k.task(Status::InProgress, "");
    k.start(id, "oak");
    k.h.on_board(|b| {
        task_list::report(
            &mut b.list,
            "oak",
            "Oak",
            Some(("done", "Exported 12 rows")),
            9,
        )
    });
    let run = String::from("oak");
    k.event(id, task_list::WorkerEvent::ReportedDone { run });
    k.work("oak", ("ended", false, 0));
    reopen(&mut k, true);
    k.settle();
    assert_eq!(k.checks(), [id]);
    assert!(k.w.queue[0].input.contains("Exported 12 rows"));
}
