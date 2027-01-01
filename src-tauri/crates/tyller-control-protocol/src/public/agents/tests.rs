use super::*;
use serde_json::json;
fn assert_invalid(op: &str, args: Value) {
    let e = validate(op, args.clone()).unwrap_err();
    assert!(e.starts_with("invalid_params:"), "{op} {args}: {e}");
}
#[test]
fn ops_lists_and_unknown_ops_are_rejected() {
    assert_eq!(
        (
            AGENT_OPS.len(),
            AGENT_OPS[0],
            AGENT_OPS[AGENT_OPS.len() - 1]
        ),
        (13, "agent_list", "task_complete")
    );
    for op in ["run_command", "role_list", "skill_list", "skill_read"] {
        assert!(
            validate(op, json!({}))
                .unwrap_err()
                .starts_with("unsupported:"),
            "{op}"
        );
    }
    for op in AGENT_OPS {
        assert_invalid(op, json!(null));
        assert_invalid(op, json!([]));
        assert_invalid(op, json!("x"));
    }
}

#[test]
fn titles_and_report_states_are_validated() {
    for op in ["agent_spawn", "agent_assign", "task_create"] {
        let mut args = json!({"name":"a","brief":"b","requestId":"q"});
        if op == "agent_spawn" {
            args["provider"] = json!("claude");
        }
        args["title"] = json!("short title");
        assert_eq!(validate(op, args.clone()).unwrap(), args);
        for bad in [
            json!(""),
            json!("   "),
            json!("a\nb"),
            json!("a".repeat(81)),
            json!(1),
        ] {
            let mut args = args.clone();
            args["title"] = bad.clone();
            assert_invalid(op, args);
        }
        let mut long = args.clone();
        long["title"] = json!("é".repeat(80));
        assert_eq!(
            validate(op, long.clone()).unwrap(),
            long,
            "80 characters, not bytes"
        );
        let mut args = json!({"name":"a","brief":"b","requestId":"q"});
        if op == "agent_spawn" {
            args["provider"] = json!("claude");
        }
        assert!(validate(op, args).is_ok(), "title is optional");
    }
    for state in ["progress", "question", "done", "failed"] {
        let args = json!({"message":"m","state":state});
        assert_eq!(validate("task_report", args.clone()).unwrap(), args);
    }
    for bad in [json!(""), json!("Done"), json!("in_progress"), json!(1)] {
        assert_invalid("task_report", json!({"message":"m","state":bad}));
    }
    for direction in ["a\u{200E}b", "a\u{202E}b", "a\u{2066}b"] {
        assert_invalid("task_create", json!({"title": direction, "requestId": "q"}));
        assert_invalid(
            "task_create",
            json!({"title": "t", "note": direction, "requestId": "q"}),
        );
    }
    for note in [json!("a\nb"), json!("a".repeat(241)), json!(1)] {
        assert_invalid(
            "task_create",
            json!({"title": "t", "note": note, "requestId": "q"}),
        );
    }
    let note = json!({"title": "t", "note": "n".repeat(240), "requestId": "q"});
    assert_eq!(validate("task_create", note.clone()).unwrap(), note);
    let empty_note = json!({"title": "t", "note": "", "requestId": "q"});
    assert_eq!(
        validate("task_create", empty_note.clone()).unwrap(),
        empty_note
    );
}

#[test]
fn task_create_accepts_each_form_and_refuses_a_mix() {
    let new_form = json!({"title": "Fix CSV import", "note": "Check the parser", "requestId": "q"});
    assert_eq!(validate("task_create", new_form.clone()).unwrap(), new_form);
    let old_form = json!({"name": "a", "title": "Fix", "brief": "b", "requestId": "q"});
    assert_eq!(validate("task_create", old_form.clone()).unwrap(), old_form);
    let old_without_title = json!({"name": "a", "brief": "b", "requestId": "q"});
    assert_eq!(
        validate("task_create", old_without_title.clone()).unwrap(),
        old_without_title
    );
    for mixed in [
        json!({"name": "a", "brief": "b", "note": "n", "requestId": "q"}),
        json!({"name": "a", "title": "t", "requestId": "q"}),
        json!({"brief": "b", "title": "t", "requestId": "q"}),
        json!({"title": "t", "note": "n"}),
        json!({"requestId": "q"}),
    ] {
        assert_invalid("task_create", mixed);
    }
}

#[test]
fn task_update_needs_a_change_and_a_known_status() {
    let full =
        json!({"task": 3, "revision": 5, "status": "waiting", "note": "Waiting", "title": "Fix"});
    assert_eq!(validate("task_update", full.clone()).unwrap(), full);
    for status in [
        "planned",
        "in_progress",
        "waiting",
        "needs_you",
        "done",
        "canceled",
    ] {
        let args = json!({"task": 1, "revision": 0, "status": status});
        assert_eq!(validate("task_update", args.clone()).unwrap(), args);
    }
    for bad in [
        json!({"task": 3, "revision": 5}),
        json!({"task": 3, "revision": 5, "status": "Done"}),
        json!({"task": 0, "revision": 5, "status": "done"}),
        json!({"task": 3, "status": "done"}),
        json!({"task": 3, "revision": 5, "note": "a".repeat(241)}),
        json!({"task": 3, "revision": 5, "title": ""}),
        json!({"task": 3, "revision": 5, "status": "done", "extra": 1}),
    ] {
        assert_invalid("task_update", bad);
    }
}

#[test]
fn task_links_are_optional_and_positive() {
    for op in ["agent_spawn", "agent_assign"] {
        let mut args = json!({"name": "a", "brief": "b", "requestId": "q"});
        if op == "agent_spawn" {
            args["provider"] = json!("claude");
        }
        let with = json!({"task": 3});
        args.as_object_mut()
            .unwrap()
            .extend(with.as_object().unwrap().clone());
        assert_eq!(validate(op, args.clone()).unwrap(), args);
        for task in [
            json!(0),
            json!(-1),
            json!("3"),
            json!(1.5),
            json!(4294967296u64),
        ] {
            let mut bad = args.clone();
            bad["task"] = task;
            assert_invalid(op, bad);
        }
    }
}

#[test]
fn a_task_list_page_starts_after_a_number() {
    for after in [0, 40, u64::from(u32::MAX)] {
        let args = json!({ "after": after });
        assert_eq!(validate("task_list", args.clone()).unwrap(), args);
    }
    for after in [json!(-1), json!("4"), json!(u64::from(u32::MAX) + 1)] {
        assert!(validate("task_list", json!({ "after": after })).is_err());
    }
}

#[test]
fn empty_ops_accept_only_an_empty_object() {
    for op in ["agent_list", "task_list"] {
        assert_eq!(validate(op, json!({})).unwrap(), json!({}));
        let extras = [
            json!({"origin": 1}),
            json!({"pane": 1}),
            json!({"token": "x"}),
            json!({"name": "x"}),
        ];
        for extra in extras {
            assert_invalid(op, extra);
        }
    }
}
#[test]
fn valid_args_are_normalized() {
    let cases = [
        ("agent_status", json!({"name": "a"})),
        (
            "agent_spawn",
            json!({"name": "a", "provider": "claude", "brief": "line\n\tend", "requestId": "q"}),
        ),
        (
            "agent_assign",
            json!({"name": "a", "brief": "b", "requestId": "q"}),
        ),
        ("agent_stop", json!({"name": "a", "requestId": "q"})),
        (
            "task_create",
            json!({"name": "a", "brief": "b", "requestId": "q"}),
        ),
        (
            "task_create",
            json!({"title": "Fix", "note": "Note", "requestId": "q"}),
        ),
        (
            "task_update",
            json!({"task": 3, "revision": 5, "status": "waiting"}),
        ),
        ("task_list", json!({})),
        (
            "agent_spawn",
            json!({"name": "a", "provider": "claude", "brief": "b", "task": 3, "requestId": "q"}),
        ),
        ("task_report", json!({"message": "ok\n\t"})),
        (
            "task_report",
            json!({"message": "ok", "artifact": "out/a.md"}),
        ),
        ("task_report", json!({"message": "ok", "state": "done"})),
        ("task_complete", json!({"name": "a", "revision": 3})),
    ];
    for (op, args) in cases {
        assert_eq!(validate(op, args.clone()).unwrap(), args, "{op}");
    }
}
#[test]
fn spawn_accepts_a_provider_and_leaves_a_missing_one_to_the_host() {
    let spawn = |extra: Value| {
        let mut args = json!({"name": "a", "brief": "b", "requestId": "q"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        args
    };
    for extra in [
        json!({}),
        json!({"model": "opus"}),
        json!({"provider": "claude"}),
        json!({"provider": "codex", "model": "gpt-5"}),
        json!({"provider": "claude", "model": "claude-opus-5-6[1m]"}),
        json!({"provider": "claude", "model": "us.vendor/model_x:1"}),
        json!({"provider": "claude", "model": "m".repeat(64)}),
        json!({"provider": "commandcode"}),
        json!({"provider": "my-agent-2"}),
        json!({"provider": "a".repeat(64)}),
    ] {
        let args = spawn(extra);
        assert_eq!(validate("agent_spawn", args.clone()).unwrap(), args);
    }
    for extra in [
        json!({"provider": null}),
        json!({"provider": " "}),
        json!({"role": "r"}),
        json!({"role": "r", "provider": "claude"}),
        json!({"provider": "Claude"}),
        json!({"provider": "2agent"}),
        json!({"provider": "-agent"}),
        json!({"provider": "my_agent"}),
        json!({"provider": "codex --yolo"}),
        json!({"provider": "/bin/sh"}),
        json!({"provider": "a\n"}),
        json!({"provider": "a".repeat(65)}),
        json!({"provider": "claude", "command": "sh"}),
        json!({"provider": "claude", "effort": "high"}),
    ] {
        assert_invalid("agent_spawn", spawn(extra));
    }
    for model in [
        "",
        "-opus",
        "--model",
        "a b",
        "opus\n",
        "a;b",
        "é",
        &"m".repeat(65),
    ] {
        assert_invalid(
            "agent_spawn",
            spawn(json!({"provider": "claude", "model": model})),
        );
    }
    assert_invalid(
        "agent_assign",
        json!({"name": "a", "brief": "b", "requestId": "q", "model": "opus"}),
    );
}
#[test]
fn rejects_bad_fields_and_enforces_bounds() {
    let invalid = [
        ("agent_status", json!({})),
        ("agent_status", json!({"name": "a", "origin": "remote"})),
        ("agent_status", json!({"name": "a\nb"})),
        ("agent_status", json!({"name": "a\u{0}b"})),
        ("task_report", json!({"message": "a\rb"})),
        (
            "agent_spawn",
            json!({"name": "a", "provider": "claude", "brief": "b"}),
        ),
        ("agent_stop", json!({"name": "a"})),
        ("task_report", json!({"message": 1})),
        ("task_report", json!({"message": "a", "artifact": null})),
        ("task_report", json!({"message": "a", "artifact": "a\nb"})),
        (
            "task_report",
            json!({"message": "a", "artifact": "a".repeat(1025)}),
        ),
        ("task_report", json!({"artifact": "a.md"})),
        ("task_complete", json!({"name": "a"})),
        ("task_complete", json!({"name": "a", "revision": -1})),
        ("task_complete", json!({"name": "a", "revision": 1.5})),
        ("task_complete", json!({"name": "a", "revision": "1"})),
        (
            "task_complete",
            json!({"name": "a", "revision": 4294967296u64}),
        ),
        ("agent_status", json!({"name": "é".repeat(33)})),
        (
            "agent_stop",
            json!({"name": "a", "requestId": "q".repeat(129)}),
        ),
        (
            "task_create",
            json!({"name": "a", "brief": "b".repeat(8193), "requestId": "q"}),
        ),
        ("task_report", json!({"message": "m".repeat(2049)})),
    ];
    for (op, args) in invalid {
        assert_invalid(op, args);
    }
    let ok = [
        ("agent_status", json!({"name": "é".repeat(32)})),
        (
            "agent_assign",
            json!({"name": "a", "brief": "b".repeat(8192), "requestId": "q"}),
        ),
        ("task_report", json!({"message": "m".repeat(2048)})),
        (
            "task_complete",
            json!({"name": "a", "revision": 4294967295u64}),
        ),
    ];
    for (op, args) in ok {
        assert_eq!(validate(op, args.clone()).unwrap(), args, "{op}");
    }
}

#[test]
fn one_answer_names_every_problem_as_the_caller_calls_it() {
    let args = json!({"model": "-x", "extra": 1, "requestId": "q"});
    assert_eq!(
        validate("agent_spawn", args.clone()).unwrap_err(),
        "invalid_params: unexpected field: extra; name is required; brief is required; \
         model has unsupported characters"
    );
    let shout = |key: &str| key.to_uppercase();
    assert_eq!(
        check("agent_spawn", args, &shout).unwrap_err()[1..3],
        ["NAME is required", "BRIEF is required"]
    );
}

#[test]
fn done_means_is_optional_single_line_and_editable_alone() {
    let create = json!({"title":"Test","requestId":"q","doneMeans":"🍏".repeat(240)});
    assert_eq!(validate("task_create", create.clone()).unwrap(), create);
    let clear = json!({"task":1,"revision":2,"doneMeans":""});
    assert_eq!(validate("task_update", clear.clone()).unwrap(), clear);
    for invalid in [json!("a\nb"), json!("a".repeat(241)), json!(1)] {
        assert_invalid(
            "task_update",
            json!({"task":1,"revision":2,"doneMeans":invalid}),
        );
    }
    assert_invalid(
        "task_create",
        json!({"name":"w","brief":"b","requestId":"q","doneMeans":"x"}),
    );
    assert!(validate(
        "task_update",
        json!({"task":1,"revision":2,"status":"waiting"})
    )
    .is_ok());
}

#[test]
fn task_update_takes_links_alone_and_refuses_anything_else_in_them() {
    let with = |links: Value| json!({"task": 1, "revision": 2, "links": links});
    let good = with(json!(["983618b", "#12", "https://github.com/o/r/pull/12"]));
    assert_eq!(validate("task_update", good.clone()).unwrap(), good);
    for bad in [
        json!([]),
        json!("983618b"),
        json!([1]),
        json!(["see 983618b"]),
        json!(["https://example.com/"]),
        json!(vec!["#1"; 11]),
    ] {
        let error = validate("task_update", with(bad)).unwrap_err();
        assert!(
            error.contains("links must be 1 to 10 commit hashes"),
            "{error}"
        );
    }
    let create = json!({"title": "T", "requestId": "r", "links": ["#1"]});
    assert!(validate("task_create", create).is_err());
}

#[test]
fn a_worker_that_may_not_start_one_still_hears_why() {
    let worker = ["task_report".to_owned(), "task_inbox".to_owned()];
    assert!(reaches_host("task_report", &worker) && reaches_host("agent_spawn", &worker));
    assert!(!reaches_host("agent_stop", &worker));
    assert!(!reaches_host("agent_spawn", &["notify".to_owned()]));
}
