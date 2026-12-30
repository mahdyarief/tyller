use super::*;
use serde_json::{json, Value};

fn status(f: &Fixture, op: &str, id: &str) -> Value {
    let args = json!({"operation":op,"requestId":id});
    status::lookup(&f.workspace, &f.key, &args).unwrap()
}

#[test]
fn request_status_is_scoped_read_only_and_separates_parallel_claims() {
    let f = Fixture::new();
    let j = f.running();
    let op = "agent_spawn";
    let args = json!({"requestId":"one","task":1,"brief":"private instructions"});
    let before = j.metadata(1).unwrap();
    assert_eq!(status(&f, op, "one")["status"], "not_found");
    assert_eq!(before.1.revision, j.metadata(1).unwrap().1.revision);
    let barrier = std::sync::Barrier::new(2);
    let result = std::thread::scope(|s| {
        let worker = s.spawn(|| {
            receipts::once(&f.workspace, &f.key, op, &args, || {
                barrier.wait();
                barrier.wait();
                Ok(json!({"task":1,"status":"starting","runId":"r1","brief":"secret"}))
            })
        });
        barrier.wait();
        let pending = status(&f, op, "one");
        let duplicate = receipts::once(&f.workspace, &f.key, op, &args, || panic!("duplicate"));
        let mut other = args.clone();
        other["requestId"] = json!("two");
        let parallel = receipts::once(&f.workspace, &f.key, op, &other, || {
            Ok(json!({"task":1,"status":"starting","runId":"r2"}))
        });
        barrier.wait();
        assert_eq!(pending["status"], "pending");
        assert_eq!(pending["task"], 1);
        assert_eq!(duplicate.unwrap_err(), "effect_uncertain");
        assert_eq!(parallel.unwrap()["runId"], "r2");
        worker.join().unwrap().unwrap()
    });
    assert_eq!(result["runId"], "r1");
    let before = j.metadata(1).unwrap();
    for _ in 0..2 {
        let shown = status(&f, op, "one");
        assert_eq!(shown["status"], "completed");
        assert_eq!(shown["runId"], "r1");
        assert_eq!(shown["next"], "check_worker");
        assert!(shown.get("brief").is_none());
        assert_eq!(status(&f, op, "two")["runId"], "r2");
        assert_eq!(status(&f, "agent_assign", "one")["status"], "not_found");
    }
    assert_eq!(j.metadata(1).unwrap().1.revision, before.1.revision);
    let mut key = f.key.clone();
    let query = json!({"operation":op,"requestId":"one"});
    key.activation += 1;
    assert_eq!(
        status::lookup(&f.workspace, &key, &query).unwrap()["status"],
        "not_found"
    );
    key.generation += 1;
    assert!(status::lookup(&f.workspace, &key, &query).is_err());
    let mut other = Fixture::new();
    other.workspace = f.workspace.clone();
    other.key.space.id = "other".into();
    let _second = other.running();
    assert_eq!(status(&other, op, "one")["status"], "not_found");
    receipts::once(&other.workspace, &other.key, op, &args, || {
        Ok(json!({"task":1,"runId":"other"}))
    })
    .unwrap();
    assert_eq!(status(&other, op, "one")["runId"], "other");
    assert_eq!(status(&f, op, "one")["runId"], "r1");
    let owner = Owner::Bot(f.key.space.clone(), f.key.activation);
    for task in [2, 1] {
        delegation::claim(
            &f.workspace,
            Some(&owner),
            "r1",
            Some(delegation::Claim {
                task,
                successor: Some("next".into()),
            }),
        );
        let row = status(&f, op, "one");
        assert_eq!(
            row["successorRunId"].as_str(),
            (task == 1).then_some("next")
        );
        assert!(status(&f, op, "two").get("successorRunId").is_none());
    }
    let raw = fs::read_to_string(f.segment()).unwrap();
    assert!(!raw.contains("private instructions") && !raw.contains("secret"));
}

#[test]
fn request_status_reconciles_only_exact_host_admissions_after_a_disconnect() {
    for issued in [true, false] {
        let f = Fixture::new();
        let j = f.running();
        let op = "agent_assign";
        let args = json!({"task":1,"requestId":"original","name":"oak","brief":"private"});
        let owner = Owner::Bot(f.key.space.clone(), f.key.activation);
        let crash = std::panic::catch_unwind(|| {
            receipts::dispatch(&f.workspace, &f.key, op, &args, |id| {
                let seen = if issued { id } else { "unrelated" };
                delegation::approved_request(
                    &f.workspace,
                    Some(&owner),
                    1,
                    "second",
                    None,
                    true,
                    Some(seen),
                );
                panic!("reply lost")
            })
        });
        assert!(crash.is_err());
        let old = status(&f, op, "original");
        assert_eq!(
            old["status"],
            if issued { "completed" } else { "uncertain" }
        );
        let changed = json!({"task":1,"requestId":"replacement"});
        assert_eq!(
            receipts::once(&f.workspace, &f.key, op, &changed, || panic!("replacement"))
                .unwrap_err(),
            "effect_uncertain"
        );
        drop(j);
        let mut j = f.open();
        for _ in 0..2 {
            status::reconcile(&f.workspace, &f.key).unwrap();
        }
        let page = j.page(None).unwrap();
        let ends = page
            .records
            .iter()
            .filter(|r| matches!(r.item, ChatItem::EffectEnded { .. }))
            .count();
        assert_eq!(ends, usize::from(issued));
        let mut key = f.key.clone();
        key.turn = "new".into();
        j.accept(
            "new",
            "Check receipt",
            &key,
            "desktop",
            ChatEngine::Codex,
            None,
        )
        .unwrap();
        let mut r = record(state(Running));
        r.turn = Some(key.turn.clone());
        j.append(r, Durability::Sync).unwrap();
        let replay = receipts::once(&f.workspace, &key, op, &args, || {
            panic!("must never dispatch again")
        });
        if issued {
            assert_eq!(replay.unwrap()["runId"], "second");
            assert_eq!(old["task"], 1);
        } else {
            assert_eq!(replay.unwrap_err(), "effect_uncertain");
            assert!(old.get("runId").is_none());
        }
        let query = json!({"operation":op,"requestId":"original"});
        assert_eq!(status::lookup(&f.workspace, &key, &query).unwrap(), old);
    }
}

#[test]
fn request_status_distinguishes_failures_and_preserves_valid_retries() {
    let f = Fixture::new();
    let _j = f.running();
    let op = "task_create";
    let args = json!({"requestId":"id"});
    receipts::once(&f.workspace, &f.key, op, &args, || {
        Ok(json!({"status":"failed"}))
    })
    .unwrap();
    assert_eq!(status(&f, op, "id")["next"], "retry_failed_start");
    receipts::once(&f.workspace, &f.key, op, &args, || {
        Ok(json!({"status":"planned","task":4}))
    })
    .unwrap();
    assert_eq!(status(&f, op, "id")["task"], 4);
    let op = "task_update";
    let input = json!({"task":4,"revision":2,"status":"done"});
    let query = json!({"operation":op,"arguments":input});
    let lookup = || status::lookup(&f.workspace, &f.key, &query).unwrap();
    assert!(receipts::once(
        &f.workspace,
        &f.key,
        op,
        &input,
        || Err("phase_open".into())
    )
    .is_err());
    assert_eq!(lookup()["status"], "failed");
    assert_eq!(lookup()["next"], "check_revision");
    receipts::once(&f.workspace, &f.key, op, &input, || {
        Ok(json!({"task":4,"revision":3}))
    })
    .unwrap();
    assert_eq!(lookup()["revision"], 3);
}

#[test]
fn request_status_checks_pending_approval_without_assuming_it_started() {
    let f = Fixture::new();
    let _j = f.running();
    let op = "agent_spawn";
    let args = json!({"requestId":"id"});
    receipts::once(&f.workspace, &f.key, op, &args, || {
        Ok(json!({"status":"pending_review","proposalId":"p","task":1}))
    })
    .unwrap();
    for (result, expected) in [
        ("pending", "pending"),
        ("claimed", "uncertain"),
        ("expired", "uncertain"),
        ("declined", "failed"),
    ] {
        let mut row = status(&f, op, "id");
        status::refresh(&mut row, &json!({"status":result}));
        assert_eq!(row["status"], expected);
        assert!(row["runId"].is_null());
    }
}

#[test]
fn request_status_for_questions_uses_original_arguments_and_never_returns_the_question() {
    question_receipt(json!({"context":"Export","question":"Which?"}));
}

#[test]
fn a_group_receipt_binds_all_rows_to_the_original_request() {
    question_receipt(json!({"context":"Export","question":"Which?","questions":[
            {"id":"a","question":"Which format?","choices":["CSV","PDF"]},
            {"id":"b","question":"Name?","allowText":true}
    ]}));
}

fn question_receipt(original: Value) {
    let f = Fixture::new();
    let _j = f.running();
    let mut args = original.clone();
    args["requestId"] = fingerprint((&f.key.turn, &original)).unwrap().into();
    args["status"] = json!("needs_you");
    receipts::once(&f.workspace, &f.key, "ask_owner", &args, || {
        Ok(json!({"task":8,"status":"needs_you","question":"Which?"}))
    })
    .unwrap();
    let mut query = json!({"operation":"ask_owner","arguments":original});
    let row = status::lookup(&f.workspace, &f.key, &query).unwrap();
    assert_eq!(row["task"], 8);
    assert_eq!(row["status"], "completed");
    assert!(!row.to_string().contains("Which?"));
    if let Some(rows) = query["arguments"]["questions"].as_array_mut() {
        rows.reverse();
        assert_eq!(
            status::lookup(&f.workspace, &f.key, &query).unwrap()["status"],
            "not_found"
        );
        query["arguments"]["questions"]
            .as_array_mut()
            .unwrap()
            .reverse();
    }
    query["arguments"]["question"] = json!("Other?");
    assert_eq!(
        status::lookup(&f.workspace, &f.key, &query).unwrap()["status"],
        "not_found"
    );
}
