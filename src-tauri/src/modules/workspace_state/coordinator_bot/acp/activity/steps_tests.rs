use super::super::super::{runner::drive::settle, ReplyShape};
use super::*;

/// Kilo, Antigravity and CommandCode share this stream. They differ in how
/// they name a tool, and only the first two give a kind.
fn run(frames: &[Value]) -> (String, Option<ReplyShape>) {
    let mut tools = Tools::default();
    let mut paragraph = 0;
    let mut events = vec![];
    for frame in frames {
        let event = update(frame, true, &mut paragraph).unwrap();
        events.extend(event.map(|event| tools.progress(frame, event)));
        events.extend(tools.1.take());
    }
    settle(events)
}
fn say(text: &str) -> Value {
    json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}})
}
fn call(id: &str, title: &str, kind: Value) -> Value {
    json!({"sessionUpdate":"tool_call","toolCallId":id,"title":title,"kind":kind,
        "rawInput":{"command":"cat private.txt"}})
}
fn change(id: &str, status: &str) -> Value {
    json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":status,
        "content":[{"type":"content","content":{"type":"text","text":"private output"}}]})
}

#[test]
fn every_acp_engine_keeps_steps_and_the_last_text() {
    for (engine, bridge, native, kind, label) in [
        (
            ChatEngine::Kilo,
            "tyller_task_list",
            "cat private.txt",
            json!("execute"),
            "Shell",
        ),
        (
            ChatEngine::Antigravity,
            "task_list",
            "private.txt",
            json!("read"),
            "Read",
        ),
        (
            ChatEngine::CommandCode,
            "mcp__tyller__task_list",
            "read_file: private.txt",
            Value::Null,
            "read_file",
        ),
    ] {
        let (text, shape) = run(&[
            json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"private thought"}}),
            say("Check"),
            say("ing"),
            call("a", bridge, Value::Null),
            call("b", native, kind),
            change("a", "in_progress"),
            change("b", "completed"),
            change("a", "in_progress"),
            change("a", "completed"),
            say("Resul"),
            say("t"),
        ]);
        let shape = shape.unwrap();
        let labels: Vec<_> = shape
            .steps
            .iter()
            .map(|s| (s.label.as_str(), s.at))
            .collect();
        assert_eq!(labels, [("task_list", 10), (label, 10)], "{engine:?}");
        assert_eq!(shape.total, 2);
        let answer = shape.answer.unwrap();
        assert_eq!(&text[answer.start as usize..answer.end as usize], "Result");
        assert!(!serde_json::to_string(&shape).unwrap().contains("private"));
    }
}

#[test]
fn progress_text_before_a_last_call_is_not_an_answer() {
    let (text, shape) = run(&[
        say("Checking"),
        call("a", "Read", Value::Null),
        change("a", "completed"),
    ]);
    assert_eq!(text, "Checking");
    assert!(shape.unwrap().answer.is_none());
}

#[test]
fn a_call_known_only_from_updates_or_without_an_id_is_not_guessed() {
    let late = run(&[say("one "), change("a", "completed"), say("two")]);
    assert_eq!(late, ("one two".into(), None));
    let mut unnamed = call("a", "Read", Value::Null);
    unnamed["toolCallId"] = Value::Null;
    assert!(run(&[unnamed, say("Done")]).1.is_none());
}
