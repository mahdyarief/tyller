use super::super::{runner::drive::settle, ReplyShape};
use super::protocol::Protocol;
use serde_json::{json, Value};

/// Claude and OpenClaude share this stream.
fn run(open: bool, frames: &[Value]) -> (String, Option<ReplyShape>) {
    let mut p = Protocol::new(None, false).openclaude(open);
    p.full = true;
    let init = json!({"type":"system","subtype":"init","session_id":"s","uuid":"u"});
    for frame in std::iter::once(&init).chain(frames) {
        let mut frame = frame.clone();
        frame["session_id"] = json!("s");
        p.frame(frame).unwrap();
    }
    settle(p.events)
}
fn event(event: Value) -> Value {
    json!({"type":"stream_event","event":event})
}
fn delta(index: u64, text: &str) -> Value {
    event(json!({"type":"content_block_delta","index":index,
        "delta":{"type":"text_delta","text":text}}))
}
fn start(index: u64, block: Value) -> Value {
    event(json!({"type":"content_block_start","index":index,"content_block":block}))
}
fn said(blocks: Value) -> Value {
    json!({"type":"assistant","message":{"content":blocks}})
}
fn call(id: &str, name: &str) -> Value {
    json!({"type":"tool_use","id":id,"name":name,"input":{"command":"cat private.txt"}})
}

#[test]
fn both_stream_clis_keep_steps_and_the_last_text() {
    let text = |text: &str| json!([{"type":"text","text":text}]);
    let done = json!({"type":"result","subtype":"success","is_error":false,"result":"Result"});
    for open in [false, true] {
        let (shown, shape) = run(
            open,
            &[
                start(0, json!({"type":"thinking"})),
                start(1, json!({"type":"text"})),
                delta(1, "Check"),
                delta(1, "ing"),
                said(json!([{"type":"thinking","thinking":"private thought"}])),
                said(text("Checking")),
                // Two calls at once, each streamed and then finished.
                start(2, call("a", "Bash")),
                start(3, call("b", "mcp__tyller__task_list")),
                said(json!([call("a", "Bash")])),
                said(json!([call("b", "mcp__tyller__task_list")])),
                json!({"type":"tool_progress","tool_name":"Bash","tool_use_id":"a"}),
                // A subagent's own calls are not steps of this reply.
                json!({"type":"assistant","parent_tool_use_id":"a",
                    "message":{"content":[call("c", "Read")]}}),
                start(0, json!({"type":"text"})),
                delta(0, "Result"),
                said(text("Result")),
                done.clone(),
            ],
        );
        let shape = shape.unwrap();
        assert_eq!(shown, "Checking\n\nResult");
        let labels: Vec<_> = shape
            .steps
            .iter()
            .map(|s| (s.label.as_str(), s.at))
            .collect();
        assert_eq!(labels, [("bash", 10), ("task_list", 10)]);
        let answer = shape.answer.unwrap();
        assert_eq!((answer.start, answer.end), (10, 16));
        assert!(!serde_json::to_string(&shape).unwrap().contains("private"));
    }
}

#[test]
fn a_result_that_repeats_the_progress_text_is_not_an_answer() {
    let (shown, shape) = run(
        false,
        &[
            said(json!([{"type":"text","text":"Checking"}, call("a", "Read")])),
            json!({"type":"result","subtype":"success","is_error":false,"result":"Checking"}),
        ],
    );
    assert_eq!(shown, "Checking");
    assert!(shape.unwrap().answer.is_none());
}
