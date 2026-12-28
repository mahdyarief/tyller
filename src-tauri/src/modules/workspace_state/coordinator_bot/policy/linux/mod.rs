use super::*;
use files::Target;
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
mod execute;
#[cfg(test)]
pub(in super::super) use execute::{exercise_read, exercise_review};
mod files;
mod recipe;
pub(in super::super) use execute::call;
pub(super) use recipe::probe;
const DENY: &str = "not granted";

#[derive(Clone, Debug, Eq, PartialEq)]
struct Scope {
    workspace: PathBuf,
    space: SpaceKey,
    activation: u64,
    generation: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Recipe {
    name: String,
    program: String,
    args: Vec<String>,
    seconds: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
enum Action {
    Files,
    Read,
    Write(String),
    Run(Recipe),
}
#[derive(Clone, Debug)]
struct Request {
    scope: Scope,
    target: Target,
    action: Action,
    task: Option<u32>,
}
impl Request {
    fn detail(&self, preview: bool) -> String {
        let path = &self.target.path;
        let task = self
            .task
            .map(|id| format!("Task {id} · "))
            .unwrap_or_default();
        let action = match &self.action {
            Action::Files => "Read and replace files".into(),
            Action::Read => "Read".into(),
            Action::Write(s) if preview => format!("Replace entire file with {}", json!(s)),
            Action::Write(s) => format!("Replace entire file ({} bytes)", s.len()),
            Action::Run(r) => format!(
                "{} · {} {} · {}s · isolated read-only copy, offline",
                r.name,
                r.program,
                json!(r.args),
                r.seconds
            ),
        };
        format!("{task}{action} · {path:?}")
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Once,
    Granted,
    Ask,
}
struct Entry {
    id: String,
    request: Request,
    state: State,
    expires: Instant,
}
static RULES: Mutex<Vec<Entry>> = Mutex::new(vec![]);
pub(in super::super) fn cancel_reviews(ids: &mut Vec<String>) {
    if !ids.is_empty() {
        if let Ok(mut rows) = rules() {
            rows.retain(|e| e.state != State::Pending || !ids.contains(&e.id));
        }
        ids.clear();
    }
}
pub(in super::super::super) fn pending_actions(space: &str, epoch: u64) -> usize {
    rules().map_or(0, |rows| {
        rows.iter()
            .filter(|e| {
                e.state == State::Pending
                    && e.request.scope.activation == epoch
                    && e.request.scope.space.id == space
            })
            .count()
    })
}
fn rules() -> Result<std::sync::MutexGuard<'static, Vec<Entry>>, String> {
    let mut rows = RULES.lock().map_err(|_| DENY)?;
    rows.retain(|e| e.expires > Instant::now());
    Ok(rows)
}
impl Entry {
    fn new(request: Request, state: State, seconds: u64) -> Result<Self, String> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| DENY)?;
        Ok(Self {
            id: format!("{:032x}", u128::from_be_bytes(bytes)),
            request,
            state,
            expires: Instant::now() + Duration::from_secs(seconds),
        })
    }
    fn allows(&self, r: &Request) -> bool {
        let a = &self.request;
        self.state == State::Granted
            && self.expires > Instant::now()
            && a.scope == r.scope
            && (a.task.is_none() || a.task == r.task)
            && (a.action == r.action
                || a.action == Action::Files && matches!(r.action, Action::Read | Action::Write(_)))
            && (a.action == Action::Files || a.target.path == r.target.path)
            && a.target.covers(&r.target)
    }
    fn row(&self) -> PolicyRow {
        let pending = self.state == State::Pending;
        let suffix = if self.state == State::Ask {
            " · ask each time"
        } else {
            ""
        };
        PolicyRow {
            id: self.id.clone(),
            detail: format!("{}{suffix}", self.request.detail(pending)),
            remaining: self
                .expires
                .saturating_duration_since(Instant::now())
                .as_secs(),
            pending,
            task: self.request.task,
        }
    }
}

pub(in super::super) fn edit(
    c: &Context,
    generation: u64,
    edit: &PolicyEdit,
) -> Result<ChatReply, String> {
    let scope = Scope {
        workspace: c.workspace.clone(),
        space: c.space.clone(),
        activation: c.activation,
        generation,
    };
    let mut rows = rules()?;
    let find = |rows: &[Entry], id: &str| {
        rows.iter()
            .position(|e| e.id == id && e.request.scope == scope)
            .ok_or(DENY)
    };
    match edit {
        PolicyEdit::List {} => (),
        PolicyEdit::Remove { id } => {
            let i = find(&rows, id)?;
            let removed = rows.remove(i);
            if let Action::Run(recipe) = removed.request.action {
                if removed.request.task.is_none()
                    && matches!(removed.state, State::Ask | State::Granted)
                {
                    rows.retain(|e| {
                        e.request.scope != scope
                            || !matches!(&e.request.action,Action::Run(r) if r.name==recipe.name)
                    });
                }
            }
        }
        PolicyEdit::Decide { id, choice } => {
            let i = find(&rows, id)?;
            if rows[i].state != State::Pending {
                return Err(DENY.into());
            }
            match choice {
                PolicyChoice::Deny => {
                    rows.remove(i);
                }
                PolicyChoice::Once => rows[i].state = State::Once,
                PolicyChoice::Task if rows[i].request.task.is_some() => {
                    rows[i].state = State::Granted;
                    rows[i].expires = Instant::now() + Duration::from_secs(600);
                }
                _ => return Err(DENY.into()),
            }
        }
        _ => {
            if rows.len() >= 128 {
                return Err(DENY.into());
            }
            let (path, action, minutes, state) = match edit {
                PolicyEdit::Files { path, minutes } => {
                    (path, Action::Files, *minutes, State::Granted)
                }
                PolicyEdit::Recipe {
                    name,
                    program,
                    args,
                    cwd,
                    seconds,
                    minutes,
                    automatic,
                } => {
                    let recipe = Recipe {
                        name: name.clone(),
                        program: program.clone(),
                        args: args.clone(),
                        seconds: *seconds,
                    };
                    recipe.validate()?;
                    if rows.iter().any(|e| {
                        e.request.scope == scope
                            && matches!(&e.request.action,Action::Run(r) if r.name==*name)
                    }) {
                        return Err("duplicate recipe".into());
                    }
                    (
                        cwd,
                        Action::Run(recipe),
                        *minutes,
                        if *automatic {
                            State::Granted
                        } else {
                            State::Ask
                        },
                    )
                }
                _ => unreachable!(),
            };
            if !(1..=60).contains(&minutes) {
                return Err(DENY.into());
            }
            let target = Target::new(&scope.space.root, path)?;
            if matches!(action, Action::Run(_)) && !target.dir {
                return Err(DENY.into());
            }
            rows.push(Entry::new(
                Request {
                    scope: scope.clone(),
                    target,
                    action,
                    task: None,
                },
                state,
                u64::from(minutes) * 60,
            )?);
        }
    }
    Ok(ChatReply::Policy {
        unavailable: None,
        rows: rows
            .iter()
            .filter(|e| e.request.scope == scope && e.state != State::Once)
            .map(Entry::row)
            .collect(),
    })
}
fn excerpt(mut s: String) -> String {
    s.truncate(s.floor_char_boundary(TOOL_BYTES.min(s.len())));
    s
}

#[cfg(test)]
mod tests;
