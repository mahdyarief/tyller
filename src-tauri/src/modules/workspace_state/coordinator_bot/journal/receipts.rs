//! The start is the durable claim. Only a matching completion permits replay of a result.
use super::*;
#[cfg(any(unix, test))]
use serde_json::Value;

#[cfg(any(unix, test))]
const UNKNOWN: &str = "effect_uncertain";

#[derive(Clone, Default)]
pub(super) struct Call {
    pub digest: String,
    pub end: Option<u64>,
    #[cfg(any(unix, test))]
    pub start: u64,
    #[cfg(any(unix, test))]
    pub running: Weak<()>,
}

impl Index {
    pub(super) fn index_tool(&mut self, r: &ChatRecord) {
        if r.source != "tool" {
            return;
        }
        let Some((id, digest)) = r.request.as_deref().and_then(|s| s.split_once(':')) else {
            return;
        };
        match &r.item {
            ChatItem::EffectStarted { .. } => {
                self.tool_calls.insert(
                    id.into(),
                    Call {
                        digest: digest.into(),
                        #[cfg(any(unix, test))]
                        start: r.seq,
                        ..Default::default()
                    },
                );
            }
            ChatItem::EffectEnded { .. } => {
                if let Some(call) = self.tool_calls.get_mut(id) {
                    if call.digest == digest {
                        call.end = Some(r.seq);
                    }
                }
            }
            _ => (),
        }
    }
}

// Never persist prompts, advice, diagnostics, or arbitrary engine arguments.
#[cfg(any(unix, test))]
fn summary(value: &Value) -> String {
    let mut result = serde_json::Map::new();
    for field in [
        "task",
        "revision",
        "testPolicy",
        "testOutcome",
        "question",
        "status",
        "runId",
        "proposalId",
        "delivery",
        "sameTab",
        "conversation",
        "remindAt",
        "remindWhy",
    ] {
        if let Some(v) = value.get(field).filter(|v| {
            v.is_u64()
                || v.is_boolean()
                || v.as_str().is_some_and(|s| {
                    s.len() <= 256
                        || (matches!(field, "question" | "remindWhy") && s.chars().count() <= 140)
                })
        }) {
            result.insert(field.into(), v.clone());
        }
    }
    Value::Object(result).to_string()
}

/// A start that failed had no effect, so the same request may try again, also
/// with a corrected body.
#[cfg(any(unix, test))]
fn failed_start(op: &str, receipt: &Value) -> bool {
    matches!(op, "agent_spawn" | "agent_assign" | "task_create") && receipt["status"] == "failed"
}

#[cfg(test)]
pub(in super::super) fn once(
    workspace: &Path,
    key: &TurnKey,
    op: &str,
    args: &Value,
    apply: impl FnOnce() -> Result<Value, String>,
) -> Result<Value, String> {
    dispatch(workspace, key, op, args, |_| apply())
}

#[cfg(any(unix, test))]
pub(super) fn existing(workspace: &Path, space: &SpaceKey) -> Result<Handle, String> {
    let dir = directory(workspace, space)?;
    Ok(Handle(
        WRITERS
            .lock()
            .map_err(|_| ERROR)?
            .get(&dir)
            .and_then(Weak::upgrade)
            .ok_or("stale_context")?,
    ))
}

#[cfg(any(unix, test))]
pub(in super::super) fn dispatch(
    workspace: &Path,
    key: &TurnKey,
    op: &str,
    args: &Value,
    apply: impl FnOnce(&str) -> Result<Value, String>,
) -> Result<Value, String> {
    let digest = fingerprint(args)?;
    let token = if op == "task_update" {
        &digest
    } else {
        args["requestId"].as_str().ok_or("invalid_params")?
    };
    let id = fingerprint((key.activation, op, token))?;
    // Only the running turn may own the journal. Never recreate a deleted Space.
    let mut handle = existing(workspace, &key.space)?;
    let running = Arc::new(());
    let target = if let Some(n) = args["task"].as_u64() {
        format!("task #{n}")
    } else if let Some(n) = args["parentTask"].as_u64() {
        format!("child of task #{n}")
    } else if let Some(name) = args["name"]
        .as_str()
        .or_else(|| args["id"].as_str())
        .filter(|s| {
            s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        format!("worker {name}")
    } else {
        format!("new task request {}", &id[..12])
    };
    let operation = format!("{op} {target}");
    let start = {
        let mut writer = handle.lock()?;
        if writer.read_only
            || writer.index.active.as_ref() != Some(&key.turn)
            || writer.index.generation != key.generation
        {
            return Err("stale_context".into());
        }
        if let Some(call) = writer.index.tool_calls.get(&id).cloned() {
            let same = call.digest == digest;
            let Some(seq) = call.end else {
                if !same {
                    return Err("request_conflict".into());
                }
                let start = status::read(&writer, call.start)?;
                drop(writer);
                return status::proof(workspace, key, &start)?.ok_or_else(|| UNKNOWN.into());
            };
            drop(writer);
            let ended = handle.read(seq)?.map(|record| record.item);
            // Its revision guards it: had it been saved, the same call is stale now.
            let refused = op == "task_update"
                && matches!(&ended, Some(ChatItem::EffectEnded { success: false, .. }));
            let saved = match ended {
                Some(ChatItem::EffectEnded {
                    operation,
                    receipt: Some(data),
                    success: true,
                }) if operation.split_whitespace().next() == Some(op) => {
                    serde_json::from_str::<Value>(&data).ok()
                }
                _ => None,
            };
            if !refused && !saved.as_ref().is_some_and(|saved| failed_start(op, saved)) {
                if !same {
                    return Err("request_conflict".into());
                }
                return saved.ok_or_else(|| UNKNOWN.into());
            }
            writer = handle.lock()?;
            // The turn ended, or another call took this second try first.
            if writer.index.active.as_ref() != Some(&key.turn)
                || writer.index.generation != key.generation
                || writer.index.tool_calls.get(&id).and_then(|c| c.end) != Some(seq)
            {
                return Err("stale_context".into());
            }
        }
        status::check_replacement(&writer, key, op, args)?;
        let mut start = ChatRecord {
            version: 1,
            seq: 0,
            revision: 0,
            timestamp_ms: 0,
            turn: Some(key.turn.clone()),
            request: Some(format!("{id}:{digest}")),
            engine: writer.index.engine.unwrap_or(registry::DEFAULT),
            model: None,
            source: "tool".into(),
            item: ChatItem::EffectStarted {
                operation: operation.clone(),
            },
        };
        start.seq = writer.write(vec![start.clone()])?;
        writer.index.tool_calls.get_mut(&id).ok_or(ERROR)?.running = Arc::downgrade(&running);
        start
    };
    // Reauthorize inside apply, after syncing the claim and releasing the writer.
    let mut result = apply(&status::claim(&start)?);
    if let Ok(reply) = &mut result {
        if let Ok(Some(issued)) = status::proof(workspace, key, &start) {
            reply["task"] = issued["task"].clone();
            reply["runId"] = issued["runId"].clone();
        }
    }
    let end = ChatRecord {
        item: ChatItem::EffectEnded {
            operation,
            success: result.is_ok(),
            receipt: result.as_ref().ok().map(summary),
        },
        ..start
    };
    handle.append(end, Durability::Sync).map_err(|_| UNKNOWN)?;
    result
}

#[test]
fn receipt_preserves_multibyte_owner_questions() {
    let question = "界".repeat(140);
    let value = serde_json::json!({"task":1,"revision":2,"question":question,"context":"private"});
    let stored: Value = serde_json::from_str(&summary(&value)).unwrap();
    assert_eq!(stored["question"], question);
    assert!(stored.get("context").is_none());
}
