//! A task reads only its own repository. Only concurrent callers share an
//! answer. A later generation invalidates a result still waiting for admission.
use super::{commands::pull_number, GithubCheckState as Checks, GithubRepo, GithubState as State};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};
use std::time::{Duration, Instant};
use tyller_control_protocol::public::agents::links::{is_link, MAX_LINKS};

mod source;
pub(crate) use source::capability;
#[cfg(test)]
pub(crate) mod tests;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Seen {
    pub number: u32,
    pub state: State,
    pub head: String,
    pub checks: Option<Checks>,
}

/// Always local, bound to the actual workspace file as well as Space.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct Scope {
    pub workspace: PathBuf,
    pub space: String,
    pub root: String,
    pub activation: u64,
}

pub(crate) trait Source {
    fn repository(&self, scope: &Scope) -> Option<GithubRepo>;
    fn current(&self, scope: &Scope, repo: &GithubRepo) -> bool;
    fn read(&self, repo: &GithubRepo, number: u32) -> Option<Seen>;
}

pub(crate) fn number(link: &str) -> Option<u32> {
    if !is_link(link) {
        return None;
    }
    link.strip_prefix('#')
        .or_else(|| link.rsplit_once("/pull/").map(|(_, n)| n))?
        .parse()
        .ok()
}

fn name(repo: &GithubRepo) -> String {
    format!("{}/{}/{}", repo.host, repo.owner, repo.name).to_ascii_lowercase()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Request {
    pub scope: Scope,
    pub task: u32,
    pub revision: u64,
    pub links: Vec<String>,
}

type Key = (Scope, u32);
#[derive(Default)]
struct Flight {
    repo: Option<String>,
    result: OnceLock<Option<Seen>>,
}

#[derive(Default)]
pub(crate) struct Pool {
    active: Mutex<HashMap<Key, Weak<Flight>>>,
    discovering: Mutex<HashMap<Scope, Weak<OnceLock<Option<GithubRepo>>>>>,
}

static POOL: LazyLock<Pool> = LazyLock::new(Default::default);
const STALE: &str = "stale_context";
const LIMIT: Duration = Duration::from_secs(25);

pub(crate) struct Observation {
    pub link: String,
    pub number: u32,
    pub seen: Option<Seen>,
    flight: Arc<Flight>,
}

pub(crate) struct Batch {
    pub request: Request,
    pub repo: Option<String>,
    pub rows: Vec<Observation>,
    started: Instant,
}

impl Pool {
    fn repository(&self, source: &dyn Source, scope: &Scope) -> Result<Option<GithubRepo>, String> {
        let mut active = self.discovering.lock().map_err(|_| STALE)?;
        active.retain(|_, w| w.strong_count() != 0);
        let slot = active.entry(scope.clone()).or_default();
        let flight = slot
            .upgrade()
            .filter(|f| f.get().is_none())
            .unwrap_or_default();
        *slot = Arc::downgrade(&flight);
        drop(active);
        Ok(flight.get_or_init(|| source.repository(scope)).clone())
    }

    fn start(
        active: &mut HashMap<Key, Weak<Flight>>,
        scope: &Scope,
        repo: Option<String>,
        number: u32,
    ) -> Arc<Flight> {
        let slot = active.entry((scope.clone(), number)).or_default();
        if let Some(flight) = slot
            .upgrade()
            .filter(|f| f.repo == repo && f.result.get().is_none())
        {
            return flight;
        }
        let flight = Arc::new(Flight {
            repo,
            ..Default::default()
        });
        *slot = Arc::downgrade(&flight);
        flight
    }

    pub(crate) fn check(
        &self,
        source: &dyn Source,
        request: Request,
        only: Option<&str>,
    ) -> Result<Batch, String> {
        let started = Instant::now();
        let scope = &request.scope;
        if only.is_some_and(|link| {
            !request.links.iter().any(|item| item == link) || number(link).is_none()
        }) {
            return Err(STALE.into());
        }
        let found = self.repository(source, scope)?;
        let repo = found.as_ref().map(name);
        let mut required = BTreeMap::new();
        for link in &request.links {
            if only.is_some_and(|wanted| link != wanted) {
                continue;
            }
            let Some(n) = number(link) else { continue };
            if found
                .as_ref()
                .is_some_and(|r| pull_number(r, link) != Some(n))
            {
                continue;
            }
            required.entry(n).or_insert(link.clone());
        }
        if only.is_some() && required.is_empty() {
            return Err(STALE.into());
        }
        if required.len() > MAX_LINKS {
            return Err(
                "task_held: too many pull requests. Save links separately before Done.".into(),
            );
        }
        // Reserve the whole batch together. A simultaneous Refresh of the
        // second PR joins even while Done is waiting on the first one.
        let mut active = self.active.lock().map_err(|_| STALE)?;
        active.retain(|_, w| w.strong_count() != 0);
        let pending: Vec<_> = required
            .into_iter()
            .map(|(n, link)| {
                let flight = Self::start(&mut active, scope, repo.clone(), n);
                (n, link, flight)
            })
            .collect();
        drop(active);
        let mut rows = vec![];
        for (n, link, flight) in pending {
            let seen = flight
                .result
                .get_or_init(|| {
                    if started.elapsed() >= LIMIT {
                        return None;
                    }
                    source
                        .read(found.as_ref()?, n)
                        .filter(|s| s.number == n && !s.head.is_empty())
                })
                .clone();
            rows.push(Observation {
                link,
                number: n,
                seen,
                flight,
            });
        }
        if found.as_ref().is_some_and(|r| !source.current(scope, r)) {
            return Err(STALE.into());
        }
        Ok(Batch {
            request,
            repo,
            rows,
            started,
        })
    }

    pub(crate) fn current(&self, batch: &Batch) -> bool {
        self.active.lock().is_ok_and(|all| {
            batch.rows.iter().all(|row| {
                let key = (batch.request.scope.clone(), row.number);
                all.get(&key)
                    .is_some_and(|w| w.ptr_eq(&Arc::downgrade(&row.flight)))
            })
        })
    }
}

impl Request {
    pub(crate) fn check(
        self,
        registry: &crate::modules::workspace::WorkspaceRegistry,
        only: Option<&str>,
    ) -> Result<Batch, String> {
        POOL.check(&source::Local(registry), self, only)
    }
}

impl Batch {
    pub(crate) fn current(&self) -> bool {
        POOL.current(self)
    }

    pub(crate) fn permit(&self) -> Result<(), String> {
        if self.started.elapsed() > LIMIT {
            return Err("task_held: pull request check expired. Retry Done.".into());
        }
        for row in &self.rows {
            let why = match row.seen.as_ref().map(|s| s.state) {
                Some(State::Merged) => continue,
                Some(State::Closed | State::NotPlanned) => {
                    "closed without merging. Ask the owner how to proceed"
                }
                Some(State::Open | State::Draft) => {
                    "is still open. Set waiting and retry Done after merge"
                }
                None => {
                    "could not be verified. Set waiting and retry Done when GitHub is available"
                }
            };
            return Err(format!("task_held: pull request #{} {why}.", row.number));
        }
        Ok(())
    }
}
