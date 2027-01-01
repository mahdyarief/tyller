//! Discovery never starts a conversation or attaches a bridge.
use super::*;
use crate::modules::workspace_state::team_store;
use std::{
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

const FAILED: &str = "models_unavailable";
const STALE: &str = "model_unavailable";
pub(super) type Key = (PathBuf, &'static str);
struct Cached {
    key: Key,
    at: Instant,
    rows: Result<Vec<ChatModel>, String>,
}
static CACHE: LazyLock<Vec<Mutex<Option<Cached>>>> =
    LazyLock::new(|| entries().map(|_| Mutex::new(None)).collect());

pub(super) fn safe(id: &str) -> bool {
    crate::modules::agent_adapters::valid_model(id)
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && !id.contains("..")
        && !id.contains(['/', ':'])
}

/// Syntax only. The ACP adapter intersects these IDs with the gateway's free set.
pub(super) fn kilo_id(id: &str) -> bool {
    id.len() <= 64
        && id
            .strip_prefix("kilo/")
            .and_then(|name| name.split_once('/'))
            .is_some_and(|(provider, model)| {
                safe(provider) && safe(model.strip_suffix(":free").unwrap_or(model))
            })
}
pub(super) fn routed_id(id: &str) -> bool {
    id.len() <= 64 && id.split(['/', ':']).all(safe)
}
/// The bundled catalogue uses both bare names and provider/model.
pub(super) fn commandcode_id(id: &str) -> bool {
    let name = id.strip_suffix(":free").unwrap_or(id);
    id.len() <= 64
        && name.split_once('/').map_or_else(
            || safe(name),
            |(provider, model)| safe(provider) && safe(model),
        )
}
pub(super) fn opencode_id(id: &str) -> bool {
    id.len() <= 64 && id.strip_prefix("opencode/").is_some_and(safe)
}

pub(in super::super) fn valid(engine: ChatEngine, id: &str) -> bool {
    (engine
        .entry()
        .map_or(safe as fn(&str) -> bool, |e| e.model_id))(id)
}

pub(super) type Discover = fn(ChatEngine) -> Result<Vec<ChatModel>, String>;
fn discover(c: &Context, engine: ChatEngine) -> Result<(Key, Discover), String> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if access::full(c) && engine.entry().is_some_and(|e| e.profile.is_some()) {
        return Ok((
            (full::binary(engine).ok_or(FAILED)?, "full"),
            full::discover,
        ));
    }
    let _ = c;
    (engine.entry().ok_or(FAILED)?.catalog)(engine)
}

pub(super) fn native(engine: ChatEngine) -> Result<(Key, Discover), String> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if let Some(key) = launch::model_key(engine) {
        return Ok((key, launch::discover));
    }
    let _ = engine;
    Err(FAILED.into())
}

pub(in super::super) fn list(
    c: &Context,
    engine: ChatEngine,
    for_turn: bool,
) -> Result<Vec<ChatModel>, String> {
    let index = entries().position(|e| e.id == engine).ok_or(FAILED)?;
    // A waiter only shares discovery for this registered adapter. The launcher
    // invalidates changed binary/helper stamps before any cached result is used.
    let mut slot = CACHE[index].lock().map_err(|_| FAILED)?;
    let (key, probe) = discover(c, engine)?;
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if let Some(route) = engine.entry().and_then(|e| e.route) {
        if let Some(rows) = active_provider(key.1 == "full", (route.model)())? {
            *slot = None;
            return Ok(rows);
        }
    }
    lookup(&mut slot, key, for_turn, || probe(engine))
}

// The CLI lists Anthropic names even while its active provider serves every
// turn. With Full access it can also use a provider the relay cannot carry:
// offer only the CLI default then.
#[cfg(any(test, all(target_os = "linux", target_arch = "x86_64")))]
fn active_provider(
    full: bool,
    model: Result<Option<ChatModel>, ()>,
) -> Result<Option<Vec<ChatModel>>, String> {
    match model {
        Ok(model) => Ok(model.map(|m| vec![m])),
        Err(()) if full => Ok(Some(vec![])),
        Err(()) => Err(FAILED.into()),
    }
}

fn lookup(
    slot: &mut Option<Cached>,
    key: Key,
    for_turn: bool,
    probe: impl FnOnce() -> Result<Vec<ChatModel>, String>,
) -> Result<Vec<ChatModel>, String> {
    if let Some(cached) = slot.as_ref().filter(|c| c.key == key) {
        // Picker refreshes expire, but the turn CLI also checks the selected model.
        let ttl = if cached.rows.is_ok() { 45 } else { 5 };
        if (for_turn && cached.rows.is_ok()) || cached.at.elapsed() < Duration::from_secs(ttl) {
            return cached.rows.clone();
        }
    }
    let rows = probe().map_err(|_| FAILED.to_owned());
    *slot = Some(Cached {
        key,
        at: Instant::now(),
        rows: rows.clone(),
    });
    rows
}

pub(in super::super) fn cached(c: &Context, engine: ChatEngine) -> Vec<ChatModel> {
    cached_rows(c, engine, false)
}
pub(in super::super) fn image_support(
    c: &Context,
    engine: ChatEngine,
    model: Option<&str>,
) -> ImageSupport {
    ImageSupport::resolve(engine, model, &cached_rows(c, engine, true))
}
fn cached_rows(c: &Context, engine: ChatEngine, for_turn: bool) -> Vec<ChatModel> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if let Some(route) = engine.entry().and_then(|e| e.route) {
        match active_provider(access::full(c), (route.model)()) {
            Ok(Some(rows)) => return filter(c, engine, rows).unwrap_or_default(),
            Err(_) => return vec![],
            Ok(None) => {}
        }
    }
    let Some(index) = entries().position(|e| e.id == engine) else {
        return vec![];
    };
    let Ok(slot) = CACHE[index].try_lock() else {
        return vec![];
    };
    let Some(hit) = slot
        .as_ref()
        .filter(|v| for_turn || v.at.elapsed() < Duration::from_secs(45))
    else {
        return vec![];
    };
    if !discover(c, engine).is_ok_and(|(key, _)| key == hit.key) {
        return vec![];
    }
    let rows = hit.rows.clone().unwrap_or_default();
    drop(slot);
    filter(c, engine, rows).unwrap_or_default()
}

pub(in super::super) fn allowed(c: &Context, engine: ChatEngine) -> Result<Vec<ChatModel>, String> {
    filter(c, engine, list(c, engine, false)?)
}

/// The exact model names a worker of this agent may start with: the owner's
/// list for the Space, else what the agent reports. `None` when it reports none.
pub(in super::super) fn worker_names(
    c: &Context,
    provider: &str,
    probe: bool,
) -> Option<Vec<String>> {
    let path = team_store::path(&c.workspace, &c.space.id, &c.space.root).ok()?;
    let own = team_store::load(&path).ok()?.models;
    if !own.is_empty() {
        let listed = own.into_iter().filter(|m| m.provider == provider);
        return Some(listed.map(|m| m.model).collect());
    }
    let engine = entries().find(|e| e.id.id() == provider)?.id;
    let rows = if probe {
        filter(c, engine, list(c, engine, true).ok()?).ok()?
    } else {
        cached_rows(c, engine, true)
    };
    (!rows.is_empty()).then(|| rows.into_iter().map(|m| m.id).collect())
}

/// A model name is one of those the host offers, never a guess. Asks the agent
/// when its list was not read yet, so no lock may be held here.
pub(in crate::modules::workspace_state) fn check_worker(
    c: &Context,
    provider: &str,
    model: &str,
    inherited: bool,
) -> Result<(), String> {
    let Some(names) = worker_names(c, provider, true) else {
        return Ok(());
    };
    if names.iter().any(|name| name == model) {
        return Ok(());
    }
    let choice = if names.is_empty() {
        String::new()
    } else {
        format!(", or use one of these exact names: {}", names.join(", "))
    };
    let next = if inherited {
        "This worker was started with it. Call agent_spawn for the same task with another name \
         and newWorker true, and leave model out"
    } else {
        "Send the request again and leave model out"
    };
    Err(format!(
        "model_not_allowed:Nothing was started: {provider} has no model {model}. {next} for the \
         default of the agent{choice}."
    ))
}

/// Reads the lists that were never read, once per run of the app. The first
/// message waits a moment for them; a slow agent finishes in the background.
pub(in super::super) fn warm(c: &Context, engines: &[ChatEngine]) {
    let team = team_store::path(&c.workspace, &c.space.id, &c.space.root)
        .and_then(|path| team_store::load(&path));
    if !team.is_ok_and(|t| t.mcp && t.models.is_empty()) {
        return;
    }
    let (done, wait) = std::sync::mpsc::channel::<()>();
    for (entry, slot) in entries().zip(CACHE.iter()) {
        if !engines.contains(&entry.id) || !slot.try_lock().is_ok_and(|slot| slot.is_none()) {
            continue;
        }
        let (engine, done) = (entry.id, done.clone());
        let c = Context {
            workspace: c.workspace.clone(),
            space: c.space.clone(),
            activation: c.activation,
            // The list depends on the Space, not on who asks.
            caller: Caller::Desktop(String::new()),
        };
        std::thread::spawn(move || {
            let _ = list(&c, engine, true);
            drop(done);
        });
    }
    drop(done);
    let _ = wait.recv_timeout(Duration::from_secs(3));
}

fn filter(
    c: &Context,
    engine: ChatEngine,
    mut rows: Vec<ChatModel>,
) -> Result<Vec<ChatModel>, String> {
    let path = team_store::path(&c.workspace, &c.space.id, &c.space.root)?;
    let team = team_store::load(&path).map_err(|_| FAILED)?;
    rows.retain(|m| valid(engine, &m.id) && team.check_model(engine.id(), Some(&m.id)).is_ok());
    Ok(rows)
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(in super::super) fn probe_effort(
    c: &Context,
    engine: ChatEngine,
    id: &str,
) -> Result<(), String> {
    if !allowed(c, engine)?
        .iter()
        .any(|row| row.probe && row.id == id)
    {
        return Ok(());
    }
    let (key, _) = discover(c, engine)?;
    let rows = if key.1 == "full" {
        full::probe(engine, Some(id))?
    } else {
        launch::discover_selected(engine, Some(id))?
    };
    let row = rows
        .into_iter()
        .find(|m| m.id == id && !m.probe)
        .ok_or(STALE)?;
    let index = entries().position(|e| e.id == engine).ok_or(FAILED)?;
    let mut slot = CACHE[index].lock().map_err(|_| FAILED)?;
    let hit = slot.as_mut().filter(|v| v.key == key).ok_or(STALE)?;
    let saved = hit
        .rows
        .as_mut()
        .map_err(|_| STALE)?
        .iter_mut()
        .find(|m| m.id == id)
        .ok_or(STALE)?;
    saved.efforts = row.efforts;
    saved.default_effort = row.default_effort;
    saved.probe = false;
    Ok(())
}

pub(in super::super) fn validate_effort(
    c: &Context,
    engine: ChatEngine,
    model: Option<&str>,
    value: &str,
) -> Result<(), String> {
    if filter(c, engine, list(c, engine, true)?)?
        .iter()
        .any(|row| {
            model.map_or(row.default_model, |id| row.id == id)
                && row.efforts.iter().any(|v| v == value)
        })
    {
        Ok(())
    } else {
        Err("effort_refused".into())
    }
}

pub(in super::super) fn validate(
    c: &Context,
    engine: ChatEngine,
    model: Option<&str>,
) -> Result<(), String> {
    engine.entry().ok_or("engine_unavailable")?;
    if let Some(id) = model {
        if !valid(engine, id)
            || !list(c, engine, true)
                .and_then(|rows| filter(c, engine, rows))
                .is_ok_and(|rows| rows.iter().any(|r| r.id == id))
        {
            return Err(STALE.into());
        }
    }
    Ok(())
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(in super::super) mod wire;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) use wire::{claude, codex, openclaude};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openclaude_offers_its_active_provider_with_either_access() {
        let model = super::super::fixture::models(ChatEngine::Claude)
            .unwrap()
            .remove(0);
        for full in [true, false] {
            let rows = active_provider(full, Ok(Some(model.clone())))
                .unwrap()
                .unwrap();
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].id, model.id);
            assert!(active_provider(full, Ok(None)).unwrap().is_none());
        }
        assert!(active_provider(true, Err(())).unwrap().unwrap().is_empty());
        assert!(active_provider(false, Err(())).is_err());
    }

    #[test]
    fn a_worker_model_is_one_the_agent_reports_or_the_owner_listed() {
        let dir = tempfile::tempdir().unwrap();
        let c = Context {
            workspace: dir.path().join("workspace.json"),
            space: SpaceKey {
                id: "s".into(),
                root: "/root".into(),
            },
            activation: 1,
            caller: Caller::Desktop("main".into()),
        };
        let check = |provider, model| check_worker(&c, provider, model, false);
        assert_eq!(check("test-agent", "large"), Ok(()));
        let refused = check("test-agent", "lagre").unwrap_err();
        assert!(refused.starts_with("model_not_allowed:"), "{refused}");
        assert!(refused.contains("exact names: small, large."), "{refused}");
        assert_eq!(
            worker_names(&c, "test-agent", false).unwrap(),
            ["small", "large"]
        );
        // An agent without a list that Tyller can read works as before.
        assert_eq!(check("own-agent", "anything"), Ok(()));

        let path = team_store::path(&c.workspace, "s", "/root").unwrap();
        let mut team = team_store::load(&path).unwrap();
        team.models = vec![
            crate::modules::workspace_state::worker_roles::AllowedModel {
                provider: "codex".into(),
                model: "gpt-6.3-astra".into(),
            },
        ];
        team_store::save(&path, team).unwrap();
        assert_eq!(check("codex", "gpt-6.3-astra"), Ok(()));
        let refused = check("codex", "gpt-astra-6.3").unwrap_err();
        assert!(
            refused.contains("codex has no model gpt-astra-6.3")
                && refused.contains("gpt-6.3-astra."),
            "{refused}"
        );
        assert!(
            check("test-agent", "large").is_err(),
            "not in the owner's list"
        );
        let old = check_worker(&c, "codex", "gpt-astra-6.3", true).unwrap_err();
        assert!(
            old.contains("agent_spawn") && old.contains("newWorker"),
            "{old}"
        );
    }

    #[test]
    fn stale_success_is_reused_only_for_turns_with_the_same_install() {
        let key = (PathBuf::from("fixture"), "1");
        let mut slot = None;
        let probe = || super::super::fixture::models(ChatEngine::Claude);
        lookup(&mut slot, key.clone(), false, probe).unwrap();
        slot.as_mut().unwrap().at -= Duration::from_secs(46);
        let rows = lookup(&mut slot, key.clone(), true, || panic!()).unwrap();
        assert!(rows.iter().any(|m| m.id == "small"));
        assert!(lookup(&mut slot, key.clone(), false, || Err("expired".into())).is_err());
        slot.as_mut().unwrap().at -= Duration::from_secs(6);
        lookup(&mut slot, key, true, probe).unwrap();
        assert!(
            lookup(&mut slot, (PathBuf::from("fixture"), "2"), true, || Err(
                "changed".into()
            ))
            .is_err()
        );
    }

    #[cfg(unix)]
    #[test]
    #[ignore = "manual fake CLI startup measurement"]
    fn fake_cli_start() {
        let cli = |mode: &str| {
            assert!(std::process::Command::new("/usr/bin/python3")
                .env_clear()
                .args([
                    "-I",
                    "-c",
                    "import sys,time; time.sleep(.1 if sys.argv[1]=='list' else 0)",
                    mode
                ])
                .status()
                .unwrap()
                .success());
        };
        for reuse in [false, true] {
            let key = (PathBuf::from("fixture"), "1");
            let mut slot = None;
            let probe = || {
                cli("list");
                super::super::fixture::models(ChatEngine::Claude)
            };
            lookup(&mut slot, key.clone(), false, probe).unwrap();
            let mut times = Vec::new();
            for _ in 0..5 {
                slot.as_mut().unwrap().at -= Duration::from_secs(46);
                let start = Instant::now();
                lookup(&mut slot, key.clone(), reuse, probe).unwrap();
                cli("turn");
                times.push(start.elapsed());
            }
            eprintln!("reuse={reuse} {times:?}");
        }
    }
}
