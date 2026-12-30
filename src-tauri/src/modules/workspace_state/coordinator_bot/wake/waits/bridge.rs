//! Private Coordinator only. The connection identifies the turn, never its arguments.
use super::*;
use serde_json::{json, Value};
use tyller_control_protocol::bot::waits::{parse, Edit};

pub(in super::super::super::super) fn dispatch(
    app: &AppHandle,
    identity: &grant::VerifiedConnection,
    key: &TurnKey,
    args: Value,
) -> Result<Value, String> {
    let edit = parse(&args)?;
    let (repo, available) = if matches!(edit, Edit::List {}) {
        super::super::capability(app, &key.space.root)
    } else {
        (None, false)
    };
    let repository = match &edit {
        Edit::Set(ask) if ask.trigger == WaitTrigger::Pull => {
            validate_pull(app, &key.space.root, ask)?;
            Some(repository(app, &key.space.root)?)
        }
        _ => None,
    };
    let origin = Origin {
        via_mcp: true,
        repository,
    };
    let slot = SPACES
        .lock()
        .map_err(|_| BLOCKED)?
        .get(&key.space.id)
        .cloned()
        .ok_or(STALE)?;
    let mut guard = slot.lock().map_err(|_| BLOCKED)?;
    let w = guard.as_mut().ok_or(STALE)?;
    if w.blocked
        || w.space != key.space
        || w.change.activation_epoch != key.activation
        || !w
            .active
            .as_ref()
            .is_some_and(|a| !a.stopped && &a.key == key)
    {
        return Err(STALE.into());
    }
    let c = Context {
        space: key.space.clone(),
        activation: key.activation,
        workspace: w.workspace.clone(),
        caller: lifecycle::caller(app, key).ok_or(STALE)?,
    };
    let host: Arc<dyn Host> = Arc::new(app.clone());
    let tool = Some(grant::ReadTool::TaskWait);
    let at = now();
    let action = match edit {
        Edit::Set(ask) => ChatAction::WaitTask(ask),
        Edit::Cancel(cancel) => ChatAction::CancelWait(cancel),
        Edit::List {} => {
            let can_wait = allowed(&*host, &c, w.selection.engine);
            let can_read = available && checks::readable(app, &c);
            let mut history = reads(&w.wake.pulls);
            let mut pulls = w.wake.pulls.status();
            checks::restrict(repo.as_deref(), Some(&mut history), Some(&mut pulls));
            return grant::authorized(app, identity, tool, |s, _| {
                if s.path != w.workspace {
                    return Err(STALE.into());
                }
                Ok(json!({
                    "pullRepo":repo,"canReadPull":can_read,"pullReads":history,
                    "now":at,"canWait":can_wait,"taskChanged":true,"githubEvents":false,
                    "localReminder":true,"results":"task and Coordinator chat in this Space",
                    "waits":w.wake.waits.status(),"pulls":pulls
                }))
            });
        }
    };
    access::check(app, &c, &action)?;
    let changed = w.edit_wait(&*host, &c, action, at, origin, |state, w| {
        grant::authorized(app, identity, tool, |s, _| {
            if s.path != w.workspace {
                return Err(STALE.into());
            }
            state.save(w)
        })
    })?;
    grant::check(app, identity, key, grant::ReadTool::TaskWait)?;
    let result = w
        .wake
        .waits
        .0
        .iter()
        .find(|e| e.status.ask.request == args["request"])
        .ok_or(STALE)?;
    let receipt = json!({"wait":result.status});
    if changed {
        scheduler::register(&slot, w, &host, false);
        w.wait_reply(true)?;
        let change = w.change.clone();
        drop(guard);
        host.notify(&key.space, &change);
    }
    Ok(receipt)
}
