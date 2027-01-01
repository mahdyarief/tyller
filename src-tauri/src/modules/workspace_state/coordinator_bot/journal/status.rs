//! A read of an existing claim. Only a host admission can prove a start
//! between the durable claim and its receipt.
use super::*;
use serde_json::{json, Value};

pub(super) fn read(w: &Writer, seq: u64) -> Result<ChatRecord, String> {
    w.disk
        .read(*w.index.positions.get(&seq).ok_or(ERROR)?)
        .map_err(|_| ERROR.into())
}

pub(super) fn read_claim(w: &Writer, seq: u64, key: &TurnKey) -> Result<ChatRecord, String> {
    let start = read(w, seq)?;
    let turn = start.turn.as_deref().ok_or(ERROR)?;
    if w.index.routes.turn(turn) != w.index.routes.turn(&key.turn) {
        return Err("request_conflict".into());
    }
    Ok(start)
}

pub(super) fn claim(start: &ChatRecord) -> Result<String, String> {
    fingerprint((&start.request, &start.turn, start.seq))
}

fn assignment(op: &str) -> bool {
    matches!(op, "agent_spawn" | "agent_assign" | "task_create")
}

fn operation(start: &ChatRecord) -> Result<(&str, &str), String> {
    let ChatItem::EffectStarted { operation } = &start.item else {
        return Err(ERROR.into());
    };
    operation.split_once(' ').ok_or_else(|| ERROR.into())
}

pub(super) fn proof(
    workspace: &Path,
    key: &TurnKey,
    start: &ChatRecord,
) -> Result<Option<Value>, String> {
    let (op, _) = operation(start)?;
    if !assignment(op) {
        return Ok(None);
    }
    let issued =
        super::super::delegation::issued(workspace, &key.space, key.activation, &claim(start)?)?;
    Ok(issued.map(|(task, run)| json!({"status":"starting","task":task,"runId":run})))
}

// A recovery may be given a fresh requestId. It cannot replace an interrupted
// assignment by changing that token. Other turns are independent requests.
pub(super) fn check_replacement(
    w: &Writer,
    key: &TurnKey,
    op: &str,
    args: &Value,
) -> Result<(), String> {
    if !assignment(op) {
        return Ok(());
    }
    for call in w
        .index
        .tool_calls
        .values()
        .filter(|c| c.end.is_none() && c.running.strong_count() == 0)
    {
        let start = read(w, call.start)?;
        if start.turn.as_ref() != Some(&key.turn) {
            continue;
        }
        let (previous, target) = operation(&start)?;
        if !assignment(previous) {
            continue;
        }
        let old = target
            .strip_prefix("task #")
            .and_then(|id| id.parse::<u64>().ok());
        if !old
            .zip(args["task"].as_u64())
            .is_some_and(|(old, new)| old != new)
        {
            return Err("effect_uncertain".into());
        }
    }
    Ok(())
}

fn key_for(key: &TurnKey, args: &Value) -> Result<String, String> {
    let op = args["operation"].as_str().ok_or("invalid_params")?;
    let token = match op {
        "task_update" => fingerprint(&args["arguments"])?,
        "ask_owner" => fingerprint((&key.turn, &args["arguments"]))?,
        _ => args["requestId"]
            .as_str()
            .ok_or("invalid_params")?
            .to_owned(),
    };
    fingerprint((key.activation, op, token))
}

fn show(op: &str, status: &str, next: &str, value: &Value) -> Value {
    let mut row = json!({"operation":op,"status":status,"next":next});
    for field in ["task", "runId", "revision", "proposalId"] {
        if let Some(v) = value.get(field) {
            row[field] = v.clone();
        }
    }
    if let Some(result) = value["status"].as_str() {
        row["result"] = json!(result);
    }
    row
}

fn with_successor(workspace: &Path, key: &TurnKey, mut row: Value) -> Value {
    if let Some(run) = row["runId"].as_str() {
        let (_, claim) =
            super::super::delegation::recall(workspace, &key.space, key.activation, run);
        if let Some(next) = claim
            .filter(|c| row["task"] == c.task)
            .and_then(|c| c.successor)
            .filter(|s| !s.is_empty() && s != run)
        {
            row["successorRunId"] = json!(next);
            row["next"] = json!("check_worker");
        }
    }
    row
}

pub(in super::super) fn refresh(row: &mut Value, state: &Value) {
    let (status, next) = match state["status"].as_str() {
        Some("declined") => ("failed", "check_task"),
        Some("claimed" | "expired") => ("uncertain", "check_worker"),
        _ => return,
    };
    row["result"] = state["status"].clone();
    row["status"] = json!(status);
    row["next"] = json!(next);
}

pub(in super::super) fn lookup(
    workspace: &Path,
    key: &TurnKey,
    args: &Value,
) -> Result<Value, String> {
    let id = key_for(key, args)?;
    let handle = receipts::existing(workspace, &key.space)?;
    let (call, start, end) = {
        let w = handle.lock()?;
        if w.read_only
            || w.space != key.space
            || !w.index.routes.running(&key.turn)
            || w.index.generation != key.generation
        {
            return Err("stale_context".into());
        }
        let Some(call) = w.index.tool_calls.get(&id) else {
            return Ok(show(
                args["operation"].as_str().ok_or("invalid_params")?,
                "not_found",
                "verify_before_retry",
                &Value::Null,
            ));
        };
        (
            call.clone(),
            read_claim(&w, call.start, key)?,
            call.end.map(|seq| read(&w, seq)).transpose()?,
        )
    };
    let (op, target) = operation(&start)?;
    if args["operation"] != op {
        return Err(ERROR.into());
    }
    let mut saved = json!({});
    if let Some(task) = target
        .strip_prefix("task #")
        .and_then(|t| t.parse::<u32>().ok())
    {
        saved["task"] = json!(task);
    }
    if let Some(end) = end {
        let ChatItem::EffectEnded {
            success,
            receipt,
            operation,
        } = end.item
        else {
            return Err(ERROR.into());
        };
        if operation.split_whitespace().next() != Some(op) {
            return Err(ERROR.into());
        }
        if !success {
            let next = if op == "task_update" {
                "check_revision"
            } else {
                "verify_before_retry"
            };
            return Ok(show(op, "failed", next, &saved));
        }
        if let Some(mut value) = receipt
            .and_then(|v| serde_json::from_str::<Value>(&v).ok())
            .filter(Value::is_object)
        {
            if value["task"].is_null() && saved["task"].is_u64() {
                value["task"] = saved["task"].clone();
            }
            let (status, next) = match value["status"].as_str() {
                Some("failed") if assignment(op) => ("failed", "retry_failed_start"),
                Some("switching") => ("pending", "check_worker"),
                Some("pending_review") => ("pending", "check_approval"),
                Some("claimed" | "already_proposed") => ("uncertain", "check_worker"),
                Some("declined" | "blocked" | "limit_reached" | "expired" | "worker_free") => {
                    ("failed", "check_task")
                }
                Some("waiting_paste") => ("pending", "owner_paste"),
                Some("starting" | "already_continued") => ("completed", "check_worker"),
                _ => ("completed", "use_receipt"),
            };
            return Ok(with_successor(
                workspace,
                key,
                show(op, status, next, &value),
            ));
        }
    }
    if let Some(issued) = proof(workspace, key, &start)? {
        return Ok(with_successor(
            workspace,
            key,
            show(op, "completed", "check_worker", &issued),
        ));
    }
    if call.running.strong_count() != 0 {
        return Ok(show(op, "pending", "check_again", &saved));
    }
    Ok(show(op, "uncertain", "verify_before_retry", &saved))
}

/// Only recovery writes a missing receipt. A lookup never changes the journal.
pub(in super::super) fn reconcile(workspace: &Path, key: &TurnKey) -> Result<(), String> {
    let mut handle = receipts::existing(workspace, &key.space)?;
    let starts = {
        let w = handle.lock()?;
        if w.read_only || w.index.generation != key.generation {
            return Err("stale_context".into());
        }
        w.index
            .tool_calls
            .values()
            .filter(|c| c.end.is_none() && c.running.strong_count() == 0)
            .map(|c| read(&w, c.start))
            .collect::<Result<Vec<_>, _>>()?
    };
    for start in starts
        .into_iter()
        .filter(|s| s.turn.as_ref() == Some(&key.turn))
    {
        let Some(issued) = proof(workspace, key, &start)? else {
            continue;
        };
        let ChatItem::EffectStarted { operation } = start.item else {
            return Err(ERROR.into());
        };
        handle.append(
            ChatRecord {
                item: ChatItem::EffectEnded {
                    operation,
                    success: true,
                    receipt: Some(issued.to_string()),
                },
                ..start
            },
            Durability::Sync,
        )?;
    }
    Ok(())
}
