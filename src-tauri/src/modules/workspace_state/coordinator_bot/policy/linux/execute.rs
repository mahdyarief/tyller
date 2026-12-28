use super::*;
use grant::{authorized, ReadTool::Direct};
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    task: Option<u32>,
    path: Option<String>,
    content: Option<String>,
    name: Option<String>,
}
const REPLACE_ONLY: &str = "replace_only";
fn prepare(scope: Scope, call: Call) -> Result<Request, String> {
    let Args {
        task,
        path,
        content,
        name,
    } = serde_json::from_value(call.arguments).map_err(|_| DENY)?;
    if task == Some(0) {
        return Err(DENY.into());
    }
    let (target, action) = match (call.name.as_str(), path, content, name) {
        ("file_read", Some(p), None, None) => (Target::new(&scope.space.root, &p)?, Action::Read),
        ("file_write", Some(p), Some(s), None) if s.len() <= INPUT_BYTES => (
            Target::new(&scope.space.root, &p).map_err(|_| REPLACE_ONLY)?,
            Action::Write(s),
        ),
        ("recipe_run", None, None, Some(n)) => {
            let rows = rules()?;
            let e = rows
                .iter()
                .find(|e| {
                    e.request.scope == scope
                        && e.request.task.is_none()
                        && matches!(e.state, State::Ask | State::Granted)
                        && matches!(&e.request.action,Action::Run(r) if r.name==n)
                })
                .ok_or(DENY)?;
            (e.request.target.clone(), e.request.action.clone())
        }
        _ => return Err(DENY.into()),
    };
    if target.dir != matches!(action, Action::Run(_)) {
        return Err(DENY.into());
    }
    Ok(Request {
        scope,
        target,
        action,
        task,
    })
}

fn record(
    notify: impl FnOnce(&SpaceKey, &ChatChanged),
    key: &TurnKey,
    scope: &Scope,
    name: &str,
    summary: String,
    allowed: bool,
    event: String,
) -> Result<(), String> {
    let mut j = journal::open(&scope.workspace, &scope.space)?;
    let snapshot = j.snapshot(scope.activation)?;
    if snapshot.change.generation != scope.generation
        || snapshot.active_turn.as_ref() != Some(&key.turn)
    {
        return Err(DENY.into());
    }
    j.append(
        ChatRecord {
            version: 1,
            seq: 0,
            timestamp_ms: 0,
            revision: 0,
            turn: Some(key.turn.clone()),
            request: Some(event),
            source: "tool".into(),
            engine: snapshot.engine,
            model: None,
            item: ChatItem::Tool {
                name: name.into(),
                summary: excerpt(summary),
                allowed,
            },
        },
        journal::Durability::Sync,
    )?;
    notify(&scope.space, &j.snapshot(scope.activation)?.change);
    Ok(())
}

struct Pending(String);
impl Drop for Pending {
    fn drop(&mut self) {
        if let Ok(mut rows) = rules() {
            rows.retain(|e| e.id != self.0 || e.state == State::Granted)
        }
    }
}
fn valid(rows: &[Entry], id: &str, r: &Request) -> bool {
    rows.iter().any(|e| {
        e.id == id
            && (e.state == State::Once
                && e.request.scope == r.scope
                && e.request.task == r.task
                && e.request.action == r.action
                && e.request.target.path == r.target.path
                && e.request.target.current()
                || e.allows(r))
    }) && (!matches!(r.action, Action::Run(_))
        || rows.iter().any(|e| {
            e.request.scope == r.scope
                && e.request.task.is_none()
                && matches!(e.state, State::Ask | State::Granted)
                && e.request.action == r.action
                && e.request.target.path == r.target.path
                && e.request.target.current()
        }))
}

fn reserve(key: &TurnKey, r: &Request, full: bool) -> Result<(Pending, bool), String> {
    {
        let rows = rules()?;
        if let Some(e) = rows.iter().find(|e| e.allows(r)) {
            return Ok((Pending(e.id.clone()), false));
        }
        if rows.len() >= 128 {
            return Err(DENY.into());
        }
    }
    let entry = Entry::new(
        r.clone(),
        if full { State::Once } else { State::Pending },
        90,
    )?;
    let id = entry.id.clone();
    // Persist the pause before making a decision possible. No policy lock while
    // acquiring the writer, which is also used by the human decision path.
    let permit = Pending(id.clone());
    let insert = || {
        let mut rows = rules()?;
        if rows.len() >= 128 {
            return Err(DENY.into());
        }
        rows.push(entry);
        Ok(())
    };
    if full {
        insert()?;
    } else {
        runner::wake::request_review(key, &id, insert)?;
    }
    Ok((permit, !full))
}

fn permission(
    key: &TurnKey,
    r: &Request,
    full: bool,
    current: &dyn Fn() -> Result<(), String>,
    notify: impl Fn(),
    announce: impl FnOnce() -> Result<(), String>,
) -> Result<Pending, String> {
    let (permit, wait) = reserve(key, r, full)?;
    if !wait {
        return Ok(permit);
    }
    notify();
    let decision = announce().and_then(|_| loop {
        current()?;
        {
            let rows = rules()?;
            let e = rows.iter().find(|e| e.id == permit.0).ok_or(DENY)?;
            if e.state != State::Pending {
                break Ok(());
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    });
    if decision.is_err() {
        if let Ok(mut rows) = rules() {
            rows.retain(|e| e.id != permit.0 || e.state != State::Pending);
        }
    }
    let resumed = runner::wake::finish_review(key, &permit.0);
    notify();
    decision?;
    resumed?;
    Ok(permit)
}

enum Started {
    File(String),
    Process(recipe::Running),
}
fn perform(
    app: &AppHandle,
    call_id: &str,
    identity: &VerifiedConnection,
    key: &TurnKey,
    r: &Request,
    name: &str,
    connected: &dyn Fn() -> bool,
) -> Result<(bool, String), String> {
    let check_task =
        |session: &crate::modules::workspace_state::Session, owner: Owner| -> Result<(), String> {
            if let Some(id) = r.task {
                let board = crate::modules::workspace_state::worker_host::bot_read(
                    app,
                    session,
                    owner,
                    grant::ReadTool::TaskList,
                    &json!({}),
                )?;
                if !board["tasks"].as_array().is_some_and(|tasks| {
                    tasks.iter().any(|t| {
                        t["id"] == id && !matches!(t["status"].as_str(), Some("done" | "canceled"))
                    })
                }) {
                    return Err(DENY.into());
                }
            }
            Ok(())
        };
    let current = || {
        authorized(app, identity, Some(Direct), |session, owner| {
            check_task(session, owner)?;
            if connected() && session.path == r.scope.workspace {
                Ok(())
            } else {
                Err(DENY.into())
            }
        })
    };
    current()?;
    use crate::modules::workspace_state::team_store;
    let path = team_store::path(&r.scope.workspace, &r.scope.space.id, &r.scope.space.root)?;
    let permit = permission(
        key,
        r,
        team_store::load(&path)?.full_access(),
        &current,
        || {
            crate::modules::workspace_state::worker_host::direct_decision_changed(
                app,
                &key.space.id,
            )
        },
        || {
            record(
                |space, change| publish(app, space, change),
                key,
                &r.scope,
                name,
                format!("Awaiting approval · {}", r.detail(false)),
                false,
                format!("review/{call_id}"),
            )
        },
    )?;
    current()?;
    if !valid(&rules()?[..], &permit.0, r) {
        return Err(DENY.into());
    }
    let mut copy = if matches!(r.action, Action::Run(_)) {
        Some(recipe::snapshot(&r.target)?)
    } else {
        None
    };
    record(
        |space, change| publish(app, space, change),
        key,
        &r.scope,
        name,
        format!("Starting · {}", r.detail(false)),
        true,
        format!("starting/{call_id}"),
    )?;
    let start = authorized(app, identity, Some(Direct), |session, owner| {
        check_task(session, owner)?;
        let rows = rules()?;
        if !connected()
            || session.path != r.scope.workspace
            || !valid(&rows, &permit.0, r)
            || !r.target.current()
        {
            return Err(DENY.into());
        }
        Ok(match &r.action {
            Action::Read => Started::File(r.target.apply(None)?),
            Action::Write(data) => Started::File(r.target.apply(Some(data))?),
            Action::Run(recipe) => {
                Started::Process(recipe::launch(recipe, copy.take().ok_or(DENY)?)?)
            }
            Action::Files => return Err(DENY.into()),
        })
    })?;
    match start {
        Started::File(s) => Ok((true, s)),
        Started::Process(p) => {
            p.finish(|| current().is_ok() && rules().is_ok_and(|rows| valid(&rows, &permit.0, r)))
        }
    }
}
pub(in super::super::super) fn call(
    app: &AppHandle,
    identity: &VerifiedConnection,
    key: &TurnKey,
    call: Call,
    connected: &dyn Fn() -> bool,
) -> Result<Value, String> {
    capability().map_err(|_| UNAVAILABLE)?;
    let workspace = authorized(app, identity, Some(Direct), |s, _| Ok(s.path.clone()))?;
    let scope = Scope {
        workspace,
        space: key.space.clone(),
        activation: key.activation,
        generation: key.generation,
    };
    let name = call.name.clone();
    let mut nonce = [0; 16];
    getrandom::fill(&mut nonce).map_err(|_| DENY)?;
    let call_id = format!("{:032x}", u128::from_be_bytes(nonce));
    let r = prepare(scope.clone(), call);
    let result = r
        .as_ref()
        .map_err(Clone::clone)
        .and_then(|r| perform(app, &call_id, identity, key, r, &name, connected));
    let detail = r.as_ref().map(|r| r.detail(false)).unwrap_or_else(|e| {
        if e == REPLACE_ONLY {
            "Can only replace an existing file".into()
        } else {
            "Invalid request".into()
        }
    });
    let ok = result.as_ref().is_ok_and(|(ok, _)| *ok);
    // Raw files and process output belong to the authorized call, never the shared log.
    record(
        |space, change| publish(app, space, change),
        key,
        &scope,
        &name,
        format!("{} · {detail}", if ok { "Completed" } else { "Failed" }),
        ok,
        format!("finished/{call_id}"),
    )?;
    result.map(|(success, output)| json!({"success":success,"output":output}))
}

#[test]
fn file_write_requires_existing_target_without_leaking_paths() {
    let (dir, c) = super::tests::fixture();
    let write = |path: &str| {
        prepare(
            super::tests::request(&c).scope,
            Call {
                name: "file_write".into(),
                arguments: json!({"path":path,"content":"# Plan"}),
            },
        )
    };
    assert_eq!(write("plan.mm.md").unwrap_err(), REPLACE_ONLY);
    assert_eq!(write(".env").unwrap_err(), REPLACE_ONLY);
    assert!(!dir.path().join("plan.mm.md").exists());
    std::fs::write(dir.path().join("plan.mm.md"), "").unwrap();
    assert!(write("plan.mm.md").is_ok());
}

#[test]
fn rejects_overrides() {
    assert!(serde_json::from_value::<Args>(json!({"name":"lint","args":["--changed"]})).is_err());
    assert!(serde_json::from_value::<Args>(json!({"path":"src","owner":"desktop"})).is_err());
}

#[test]
fn one_time_review_cannot_be_reused_or_redirected() {
    let (_dir, c) = super::tests::fixture();
    let mut r = super::tests::request(&c);
    for choice in [PolicyChoice::Deny, PolicyChoice::Once] {
        let allow = matches!(choice, PolicyChoice::Once);
        let e = Entry::new(r.clone(), State::Pending, 90).unwrap();
        let id = e.id.clone();
        let pending = Pending(id.clone());
        rules().unwrap().push(e);
        let decision = PolicyEdit::Decide {
            id: id.clone(),
            choice,
        };
        edit(&c, 4, &decision).unwrap();
        assert!(edit(&c, 4, &decision).is_err());
        assert_eq!(valid(&rules().unwrap(), &id, &r), allow);
        r.task = Some(6);
        assert!(!valid(&rules().unwrap(), &id, &r));
        drop(pending);
        assert!(!rules().unwrap().iter().any(|e| e.id == id));
        r.task = Some(3);
    }
}

#[cfg(test)]
pub(in super::super::super) fn exercise_review(
    c: &Context,
    key: &TurnKey,
    decide: impl FnOnce(&str),
) {
    let scope = Scope {
        workspace: c.workspace.clone(),
        space: c.space.clone(),
        activation: c.activation,
        generation: key.generation,
    };
    let r = prepare(
        scope,
        Call {
            name: "recipe_run".into(),
            arguments: json!({"name":"check"}),
        },
    )
    .unwrap();
    let (permit, wait) = reserve(key, &r, false).unwrap();
    assert!(wait);
    assert!(!valid(&rules().unwrap(), &permit.0, &r));
    decide(&permit.0);
    runner::wake::finish_review(key, &permit.0).unwrap();
    assert!(valid(&rules().unwrap(), &permit.0, &r));
    let Action::Run(recipe) = &r.action else {
        panic!()
    };
    let p = recipe::launch(recipe, recipe::snapshot(&r.target).unwrap()).unwrap();
    let (ok, text) = p
        .finish(|| valid(&rules().unwrap(), &permit.0, &r))
        .unwrap();
    assert!(ok && text.contains("recipe worked"), "{text}");
    drop(permit);
    assert!(!rules().unwrap().iter().any(|e| e.allows(&r)));
}

#[cfg(test)]
pub(in super::super::super) fn exercise_read(
    c: &Context,
    key: &TurnKey,
    decide: impl FnOnce(&PolicyRow),
) -> bool {
    let scope = Scope {
        workspace: c.workspace.clone(),
        space: c.space.clone(),
        activation: c.activation,
        generation: key.generation,
    };
    let r = prepare(
        scope,
        Call {
            name: "file_read".into(),
            arguments: json!({"path":"IDrouter/README.md"}),
        },
    )
    .unwrap();
    let permit = permission(
        key,
        &r,
        false,
        &|| Ok(()),
        || {},
        || {
            record(
                |_, _| {},
                key,
                &r.scope,
                "file_read",
                format!("Awaiting approval · {}", r.detail(false)),
                false,
                "review/test".into(),
            )?;
            let ChatReply::Policy { rows, .. } =
                edit(c, key.generation, &PolicyEdit::List {}).unwrap()
            else {
                panic!()
            };
            let row = rows.iter().find(|r| r.pending).unwrap();
            decide(row);
            if let Ok(mut rows) = rules() {
                if let Some(e) = rows
                    .iter_mut()
                    .find(|e| e.id == row.id && e.state == State::Pending)
                {
                    e.expires = Instant::now();
                }
            }
            Ok(())
        },
    );
    permit
        .is_ok_and(|permit| valid(&rules().unwrap(), &permit.0, &r) && r.target.apply(None).is_ok())
}
