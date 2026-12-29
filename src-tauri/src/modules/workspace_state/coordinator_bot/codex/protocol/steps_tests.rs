use super::super::super::{runner::drive::settle, ReplyShape};
use super::*;
use std::process::Command;

fn run(events: &[(&str, Value)]) -> (String, Option<ReplyShape>, bool) {
    let mut peer = Command::new("/bin/sh");
    peer.args(["-c", "cat"]);
    let mut s = Session::open(
        Transport::spawn(peer).unwrap(),
        false,
        None,
        String::new(),
        "hello".into(),
    )
    .unwrap();
    s.io.full = true;
    s.phase = Phase::Running;
    s.thread = "thread".into();
    s.turn = "turn".into();
    for (method, value) in events {
        let mut p = json!({"threadId":"thread","turnId":"turn"});
        let key = if *method == "turn/completed" {
            "turn"
        } else {
            "item"
        };
        p[key] = value.clone();
        s.handle(json!({"method":method,"params":p})).unwrap();
    }
    let completed = s
        .pending
        .iter()
        .any(|e| matches!(e, Event::Ended(Outcome::Completed)));
    let (text, shape) = settle(std::mem::take(&mut s.pending));
    (text, shape, completed)
}
fn said(id: &str, phase: Value, text: &str) -> Value {
    json!({"id":id,"type":"agentMessage","phase":phase,"text":text})
}
fn shell(id: &str) -> Value {
    json!({"id":id,"type":"commandExecution","command":"cat private.txt"})
}
fn done(items: Value) -> (&'static str, Value) {
    let turn = json!({"id":"turn","status":"completed","items":items});
    ("turn/completed", turn)
}
const START: &str = "item/started";
const END: &str = "item/completed";

#[test]
fn native_and_bridge_calls_are_steps_and_the_phase_names_the_answer() {
    let bridge = json!({"id":"b","type":"mcpToolCall","server":"tyller","tool":"task_list"});
    let last = said("n", json!("final_answer"), "Result");
    let (text, shape, completed) = run(&[
        (START, json!({"id":"r","type":"reasoning"})),
        (END, said("m", json!("commentary"), "Checking")),
        (START, shell("a")),
        (START, bridge.clone()),
        (END, bridge.clone()),
        (END, shell("a")),
        (END, said("o", json!("commentary"), "Nearly")),
        (END, last.clone()),
        // The closing list repeats what was already seen.
        done(json!([shell("a"), bridge, last, shell("late")])),
    ]);
    assert!(completed);
    let shape = shape.unwrap();
    assert_eq!(text, "Checking\n\nNearly\n\nResult");
    let labels: Vec<_> = shape.steps.iter().map(|s| s.label.as_str()).collect();
    assert_eq!(labels, ["Command", "task_list"]);
    let answer = shape.answer.unwrap();
    assert_eq!(&text[answer.start as usize..answer.end as usize], "Result");
    assert!(!serde_json::to_string(&shape).unwrap().contains("private"));
}

#[test]
fn without_phases_the_text_after_the_last_call_is_the_answer() {
    let (text, shape, _) = run(&[
        (END, said("m", Value::Null, "Checking")),
        (START, json!({"id":"f","type":"fileChange"})),
        (END, said("n", Value::Null, "Result")),
        done(json!([])),
    ]);
    let answer = shape.unwrap().answer.unwrap();
    assert_eq!(&text[answer.start as usize..answer.end as usize], "Result");
}

#[test]
fn commentary_alone_does_not_complete_a_turn() {
    let (_, shape, completed) = run(&[
        (START, shell("a")),
        (END, said("m", json!("commentary"), "Checking")),
        done(json!([])),
    ]);
    assert!(!completed);
    assert!(shape.unwrap().answer.is_none());
}
