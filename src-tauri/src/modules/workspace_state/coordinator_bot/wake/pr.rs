//! Last observation per task and repository PR. A failure changes freshness,
//! never the last successful head or its checks.
use super::*;
pub(in super::super) use crate::modules::github::checks::Seen;
use crate::modules::github::checks::{Batch, Request, Scope};
use crate::modules::github::{GithubCheckState as Checks, GithubState as State};
use crate::modules::workspace_state::worker_host::Workers;
use std::collections::BTreeMap;

mod read;
use read::{Reader, Reading};
#[cfg(test)]
pub(super) use read::{Reader as Fixture, Reading as ResultRead};
const MAX: usize = 50;

#[derive(Clone, Serialize, Deserialize)]
struct Look {
    link: String,
    seen: Seen,
    at: u64,
    #[serde(default)]
    repo: Option<String>,
    #[serde(default)]
    attempted_at: Option<u64>,
    #[serde(default)]
    stale: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct TaskReads {
    // Older hosts still see one conservative hold on downgrade.
    #[serde(flatten)]
    first: Look,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    more: Vec<Look>,
}

impl TaskReads {
    fn iter(&self) -> impl Iterator<Item = &Look> {
        std::iter::once(&self.first).chain(&self.more)
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Pulls(BTreeMap<u32, TaskReads>);

pub(super) struct Read {
    pub task: u32,
    pub link: String,
    pub repo: Option<String>,
    pub number: u32,
    pub attempted_at: u64,
    pub stale: bool,
    pub last_success: Option<u64>,
}

impl Pulls {
    fn rows(&self) -> impl Iterator<Item = (u32, &Look)> {
        self.0
            .iter()
            .flat_map(|(&task, rows)| rows.iter().map(move |r| (task, r)))
    }

    pub(super) fn reads(&self) -> Vec<Read> {
        self.rows()
            .map(|(task, r)| Read {
                task,
                link: r.link.clone(),
                repo: r.repo.clone(),
                number: r.seen.number,
                attempted_at: r.attempted_at.unwrap_or(r.at),
                stale: r.stale || r.attempted_at.is_none(),
                last_success: (r.at != 0).then_some(r.at),
            })
            .collect()
    }

    pub(super) fn status(&self) -> Vec<PullStatus> {
        self.rows()
            .filter(|(_, r)| r.at != 0)
            .map(|(task, r)| r.seen.status(task, r.link.clone(), r.at))
            .collect()
    }

    // Old links can fall off the bounded task list without changing its
    // revision. Do not let those holds evict a newly linked PR.
    fn retain_current(&mut self, batch: &Batch) {
        let task = batch.request.task;
        let Some(old) = self.0.remove(&task) else {
            return;
        };
        let mut rows = std::iter::once(old.first)
            .chain(old.more)
            .filter_map(|mut r| {
                if matches!((&batch.repo, &r.repo), (Some(a), Some(b)) if a != b) {
                    return None;
                }
                let links = &batch.request.links;
                if !links.contains(&r.link) {
                    let repo = r.repo.as_ref()?;
                    let short = format!("#{}", r.seen.number);
                    let url = format!("https://{repo}/pull/{}", r.seen.number);
                    r.link = links
                        .iter()
                        .find(|l| **l == short || l.eq_ignore_ascii_case(&url))?
                        .clone();
                }
                Some(r)
            });
        if let Some(first) = rows.next() {
            self.0.insert(
                task,
                TaskReads {
                    first,
                    more: rows.collect(),
                },
            );
        }
    }

    fn note(
        &mut self,
        task: u32,
        link: String,
        repo: Option<String>,
        number: u32,
        seen: Option<Seen>,
        at: u64,
    ) -> Option<String> {
        let mut rows: Vec<_> = self
            .0
            .remove(&task)
            .into_iter()
            .flat_map(|r| std::iter::once(r.first).chain(r.more))
            .collect();
        // A changed repository must never inherit the old head of a short link.
        let index = rows.iter().position(|r| {
            if r.seen.number != number {
                return false;
            }
            match (&repo, &r.repo) {
                (Some(now), Some(old)) => now == old,
                (None, Some(old)) => {
                    link == format!("#{number}")
                        || link.eq_ignore_ascii_case(&format!("https://{old}/pull/{number}"))
                }
                _ => r.link == link,
            }
        });
        let old = index.map(|i| &rows[i]);
        let line = seen
            .as_ref()
            .filter(|s| old.is_none_or(|r| r.at == 0 || r.seen != **s))
            .map(|s| s.line(task));
        let stale = seen.is_none();
        let success = if stale { old.map_or(0, |r| r.at) } else { at };
        let repo = repo.or_else(|| old.and_then(|r| r.repo.clone()));
        // at == 0 is a missing success. No status, head or CI is exposed for it.
        let seen = seen
            .or_else(|| old.map(|r| r.seen.clone()))
            .unwrap_or_else(|| Seen {
                number,
                state: State::Open,
                head: String::new(),
                checks: None,
            });
        if let Some(i) = index {
            rows.remove(i);
        }
        rows.retain(|r| r.link != link);
        rows.push(Look {
            link,
            repo,
            seen,
            at: success,
            attempted_at: Some(at),
            stale,
        });
        rows.sort_by_key(|r| (!r.stale && r.seen.over(), std::cmp::Reverse(r.attempted_at)));
        rows.truncate(tyller_control_protocol::public::agents::links::MAX_LINKS);
        self.0.insert(
            task,
            TaskReads {
                first: rows.remove(0),
                more: rows,
            },
        );
        if self.0.len() > MAX {
            let oldest = self
                .0
                .iter()
                .filter(|(&id, _)| id != task)
                .min_by_key(|(_, r)| r.iter().map(|l| l.attempted_at.unwrap_or(l.at)).max());
            if let Some(id) = oldest.map(|(&id, _)| id) {
                self.0.remove(&id);
            }
        }
        line
    }
}

impl Seen {
    fn status(&self, task: u32, link: String, at: u64) -> PullStatus {
        PullStatus {
            task,
            link,
            number: self.number,
            state: self.state,
            head: self.head.clone(),
            checks: self.checks,
            at,
        }
    }
    fn over(&self) -> bool {
        matches!(self.state, State::Merged | State::Closed)
    }

    fn line(&self, task: u32) -> String {
        let head = self.head.get(..7).unwrap_or(&self.head);
        let state = match (self.state, self.checks) {
            (State::Merged, _) => "merged",
            (State::Closed | State::NotPlanned, _) => "closed without a merge",
            (_, Some(Checks::Failed)) => "checks failed",
            (_, Some(Checks::Running)) => "checks running",
            (_, Some(Checks::Passed)) => "checks passed",
            (_, Some(Checks::Skipped)) => "checks skipped",
            (_, None) => "no checks",
        };
        format!(
            "Pull request #{} · {state} at {head} · Task #{task}",
            self.number
        )
    }
}

impl Writer {
    /// Keeps an answer of GitHub. The rights can have changed while it was
    /// read, so they are checked again.
    pub(super) fn note_pull(
        &mut self,
        host: &dyn Host,
        c: &Context,
        ask: PullAsk,
        seen: Seen,
        at: u64,
    ) -> Result<(), String> {
        let action = ChatAction::ReadPull(ask.clone());
        let PullAsk { task, link } = ask;
        if self.change.activation_epoch != c.activation || !host.current(c, &action) {
            return Err(STALE.into());
        }
        if self.blocked {
            return Err(BLOCKED.into());
        }
        let mut next = self.wake.clone();
        let ended = seen
            .over()
            .then(|| format!("Pull request #{}", seen.number));
        let line = next
            .pulls
            .note(task, link, None, seen.number, Some(seen), at);
        next.reminders.looked(task);
        if let Some(reason) = ended {
            next.reminders.finish(task, &reason);
        }
        next.save(self)?;
        self.wake = next;
        line.map_or(Ok(()), |line| self.notice(line))
    }
}

/// Called by the timer without the writer or workspace lock.
pub(super) fn check(
    app: &impl Reader,
    c: &Context,
    ask: &PullAsk,
    revision: u64,
) -> Result<Reading, String> {
    let request = read::snapshot(app, c, ask)?;
    if request.revision != revision {
        return Err(STALE.into());
    }
    let batch = app.read(request, &ask.link)?;
    Ok(Reading {
        request: ask.clone(),
        by: Principal::from(c),
        batch,
        at: now(),
    })
}

#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "The scheduler owns the ReadPull entry point until integration"
    )
)]
pub(super) fn refresh(app: &impl Reader, c: Context, ask: PullAsk) -> Result<ChatReply, String> {
    let revision = app.task(&c, &ask)?.0;
    let reading = check(app, &c, &ask, revision)?;
    let reply = app.commit(c, &reading)?;
    if !reading.available() {
        return Err("github_unavailable".into());
    }
    Ok(reply)
}
