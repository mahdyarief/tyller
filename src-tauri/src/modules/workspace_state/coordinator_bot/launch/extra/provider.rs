//! Read only the host's OpenClaude settings. A Space must never select the
//! destination by planting a legacy .openclaude-profile.json in its cwd.
use super::super::super::{
    engine,
    registry::{self, models},
    ChatModel,
};
use super::*;
use serde_json::Value;
use std::{io::Read, net::IpAddr, os::unix::fs::OpenOptionsExt};

pub(in super::super) struct Route {
    base: tauri::Url,
    name: String,
    pub(super) model: String,
    key: String,
}

fn read(path: &Path) -> Result<Option<Value>, ()> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(file) => file,
        _ => return Err(()),
    };
    let meta = file.metadata().map_err(|_| ())?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.len() > 8 * 1024 * 1024
        || path.canonicalize().as_deref().ok() != Some(path)
    {
        return Err(());
    }
    let mut bytes = Vec::new();
    file.take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| ())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| ())?;
    value.is_object().then_some(Some(value)).ok_or(())
}

// Pinned CLI vendor and gateway descriptors with chat/completions or
// local OpenAI shims. OAuth, Azure and native protocol routes stay out.
fn compatible(kind: &str) -> bool {
    matches!(
        kind,
        "openai"
            | "custom"
            | "openrouter"
            | "deepseek"
            | "ollama"
            | "lmstudio"
            | "groq"
            | "together"
            | "fireworks"
            | "moonshot"
            | "longcat"
            | "nearai"
            | "venice"
            | "xai"
            | "xiaomi-mimo"
            | "zai"
            | "aimlapi"
            | "api-route"
            | "apismart"
            | "atomic-chat"
            | "concentrate"
            | "dashscope-cn"
            | "dashscope-intl"
            | "hicap"
            | "llmtr"
            | "merge-gateway"
            | "nvidia-nim"
            | "opencode"
            | "opencode-go"
            | "orcarouter"
            | "rapid-mlx"
            | "requesty"
            | "runcrate"
            | "straitly"
    )
}

fn local(host: &str) -> bool {
    match host.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            ip.is_loopback()
                || ip.is_private()
                || (ip.octets()[0] == 100 && (64..128).contains(&ip.octets()[1]))
        }
        Ok(IpAddr::V6(ip)) => ip.is_loopback() || ip.is_unique_local(),
        Err(_) => host == "localhost",
    }
}

fn field<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default().trim()
}

impl Route {
    pub(super) fn new(kind: &str, url: &str, model: &str, key: &str) -> Result<Self, ()> {
        let base = tauri::Url::parse(url).map_err(|_| ())?;
        let host = base.host_str().ok_or(())?;
        // The relay resolves DNS names once, outside the snapshot lock, and
        // rejects the whole answer set if any address is public.
        let domain = base.domain().is_some();
        let key_optional = base.scheme() == "http"
            || local(host)
            || host.ends_with(".local")
            || base.port() == Some(11434)
            || host.contains("ollama")
            || base.path().to_ascii_lowercase().contains("ollama");
        if !compatible(kind)
            || !models::valid(ChatEngine::OpenClaude, model)
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || base.port() == Some(0)
            || !(base.scheme() == "https" || base.scheme() == "http" && (domain || local(host)))
            || (key.is_empty() && !key_optional)
            || key.len() > 4096
            || !key
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\'' | b'\\'))
            || (key.len() >= 16 && (model.contains(key) || url.contains(key)))
        {
            return Err(());
        }
        Ok(Self {
            base,
            name: kind.to_owned(),
            model: model.into(),
            key: key.into(),
        })
    }

    pub(in super::super) fn stage(&self, root: &Path) -> io::Result<()> {
        use std::io::Write;
        // Keep network authority out of the CLI environment file.
        fs::write(
            root.join("endpoint"),
            serde_json::to_vec(&(
                self.base.scheme(),
                self.base.host_str(),
                self.base.port_or_known_default(),
            ))?,
        )?;
        let mut file = fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(root.join("provider.env"))?;
        writeln!(
            file,
            "OPENCLAUDE_USE_OPENAI=1\nOPENAI_BASE_URL={}\nOPENAI_MODEL={}\nOPENAI_API_KEY={}",
            self.base.as_str().trim_end_matches('/'),
            self.model,
            self.key
        )
    }
}

fn load(home: &Path, config: Option<PathBuf>) -> Result<Option<Route>, ()> {
    let dir = config.clone().unwrap_or_else(|| home.join(".openclaude"));
    let global = match read(&dir.join(".config.json"))? {
        Some(v) => Some(v),
        None => read(&config.as_deref().unwrap_or(home).join(".openclaude.json"))?,
    };
    if let Some(v) = global {
        let active = field(&v, "activeProviderProfileId");
        if active == "__anthropic_default__" {
            return Ok(None);
        }
        if !v["providerProfiles"].is_null() {
            let rows = v["providerProfiles"].as_array().ok_or(())?;
            if !rows.is_empty() {
                let valid = |row: &&Value| {
                    ["id", "name", "provider", "model", "baseUrl"]
                        .iter()
                        .all(|k| !field(row, k).is_empty())
                };
                let mut profiles = rows.iter().filter(valid);
                let first = profiles.next().ok_or(())?;
                let p = if field(first, "id") == active {
                    first
                } else {
                    profiles.find(|p| field(p, "id") == active).unwrap_or(first)
                };
                let mut route = Route::new(
                    field(p, "provider"),
                    field(p, "baseUrl"),
                    field(p, "model"),
                    field(p, "apiKey"),
                )?;
                let name = field(p, "name");
                if name.len() <= 40
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b" ._-".contains(&b))
                    && (route.key.len() < 16 || !name.contains(&route.key))
                {
                    route.name = name.into();
                }
                return Ok(Some(route));
            }
        }
    }
    let Some(saved) = read(&dir.join(".openclaude-profile.json"))? else {
        return Ok(None);
    };
    let env = &saved["env"];
    Route::new(
        field(&saved, "profile"),
        field(env, "OPENAI_BASE_URL"),
        field(env, "OPENAI_MODEL"),
        field(env, "OPENAI_API_KEY"),
    )
    .map(Some)
}

fn config_dir() -> Option<PathBuf> {
    std::env::var_os("OPENCLAUDE_CONFIG_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

// Every send uses a fresh route. Only the non-secret UI projection is cached.
pub(in super::super) fn active(home: &Path) -> Result<Option<Route>, ()> {
    load(home, config_dir())
}

#[derive(Clone)]
pub(super) struct Summary {
    name: String,
    model: String,
}
type View = Result<Option<Summary>, ()>;

#[derive(PartialEq)]
struct Source {
    path: PathBuf,
    stamp: Option<(FileStamp, i64, i64, u64)>,
}

fn source(path: PathBuf) -> Result<Source, ()> {
    let stamp = match path.symlink_metadata() {
        Ok(m) => Some((
            (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
            m.mtime(),
            m.mtime_nsec(),
            m.len(),
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(_) => return Err(()),
    };
    Ok(Source { path, stamp })
}

struct Cached {
    files: [Source; 3],
    view: View,
}

fn cached(home: &Path, config: Option<PathBuf>, slot: &mut Option<Cached>) -> View {
    let dir = config.clone().unwrap_or_else(|| home.join(".openclaude"));
    let files = [
        source(dir.join(".config.json"))?,
        source(config.as_deref().unwrap_or(home).join(".openclaude.json"))?,
        source(dir.join(".openclaude-profile.json"))?,
    ];
    if let Some(hit) = slot.as_ref().filter(|hit| hit.files == files) {
        return hit.view.clone();
    }
    let view = load(home, config).map(|route| {
        route.map(|r| Summary {
            name: r.name,
            model: r.model,
        })
    });
    *slot = Some(Cached {
        files,
        view: view.clone(),
    });
    view
}

pub(super) fn summary(home: &Path) -> View {
    static CACHE: std::sync::Mutex<Option<Cached>> = std::sync::Mutex::new(None);
    let mut slot = CACHE.lock().map_err(|_| ())?;
    cached(home, config_dir(), &mut slot)
}

pub(in super::super::super) static ROUTE: registry::Route = registry::Route { label, model };

pub(in super::super::super) fn model() -> Result<Option<ChatModel>, ()> {
    Ok(
        summary(&dirs::home_dir().ok_or(())?)?.map(|route| ChatModel {
            probe: false,
            efforts: vec![],
            default_effort: None,
            images: crate::modules::workspace_state::coordinator_bot::ImageSupport::Unknown,
            default_model: false,
            id: route.model.clone(),
            label: route.model,
        }),
    )
}

pub(in super::super::super) fn label(full: bool) -> String {
    match dirs::home_dir().ok_or(()).and_then(|home| summary(&home)) {
        Ok(Some(route)) => return format!("OpenClaude · {}", route.name),
        Ok(None) => "OpenClaude · Anthropic",
        // Full access runs the CLI itself, which supports more providers.
        Err(()) if full => "OpenClaude",
        Err(()) => "OpenClaude · Invalid profile or unsupported protocol. Choose an OpenAI-compatible provider with /provider.",
    }
    .into()
}

pub(in super::super::super) fn start(
    request: engine::Request,
) -> Result<Box<dyn engine::Stream>, String> {
    use codex::IsolatedLauncher;
    let app = request.app.ok_or(ERROR)?;
    if request.resume.is_some() {
        return Err(ERROR.into());
    }
    let (program, dir) = Provider(ChatEngine::OpenClaude).prepare(&request.key)?;
    if let Some(route) = active(&dirs::home_dir().ok_or(ERROR)?).map_err(|_| ERROR)? {
        if request.model.as_ref().is_some_and(|m| m != &route.model) {
            return Err("model_unavailable".into());
        }
        route.stage(dir.path()).map_err(|_| ERROR)?;
    }
    let bridge = request
        .bridge
        .map(|proof| proof.launch(&app).map(codex::launcher::Bridge))
        .transpose()?;
    claude::process::launch_open(
        &program,
        dir,
        bridge,
        request.model,
        request.context,
        request.input,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn profile_order_switch_default_and_private_file() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        assert!(load(home, None).unwrap().is_none());
        let path = home.join(".openclaude.json");
        let mut config = json!({"activeProviderProfileId":"two","providerProfiles":[
            {"name":"First","id":"one","provider":"openai","baseUrl":"https://one.example/v1","model":"combo:coding","apiKey":"first-secret"},
            {"name":"Second","id":"two","provider":"custom","baseUrl":"https://two.example:8443/v1","model":"nm/deepseek/deepseek-v4.1-flash:free","apiKey":"second-secret"}
        ]});
        let write = |v: &Value| fs::write(&path, v.to_string()).unwrap();
        write(&config);
        let route = load(home, None).unwrap().unwrap();
        assert_eq!(route.model, "nm/deepseek/deepseek-v4.1-flash:free");
        assert!(!models::valid(ChatEngine::Claude, &route.model));
        let turn = tempfile::tempdir().unwrap();
        route.stage(turn.path()).unwrap();
        let env = turn.path().join("provider.env");
        assert_eq!(env.metadata().unwrap().mode() & 0o777, 0o600);
        let body = fs::read_to_string(&env).unwrap();
        assert!(
            body.contains("second-secret")
                && !body.contains("first-secret")
                && !body.contains("one.example")
        );
        drop(turn);
        assert!(!env.exists());
        for id in ["one", "missing"] {
            config["activeProviderProfileId"] = json!(id);
            write(&config);
            assert_eq!(load(home, None).unwrap().unwrap().model, "combo:coding");
        }
        config["activeProviderProfileId"] = json!("__anthropic_default__");
        write(&config);
        assert!(load(home, None).unwrap().is_none());
        let alt = home.join(".openclaude");
        fs::create_dir(&alt).unwrap();
        fs::write(alt.join(".config.json"), "{").unwrap();
        assert!(load(home, None).is_err());
        fs::write(alt.join(".config.json"), "{}").unwrap();
        fs::write(alt.join(".openclaude-profile.json"),json!({"profile":"openai","env":{"OPENAI_BASE_URL":"http://localhost:1234/v1","OPENAI_MODEL":"legacy","OPENAI_API_KEY":"fixture-key"}}).to_string()).unwrap();
        assert_eq!(load(home, None).unwrap().unwrap().model, "legacy");
    }

    #[test]
    fn reject_unsafe_routes_and_unsupported_providers() {
        for url in [
            "http://8.8.8.8",
            "http://100.128.0.1",
            "http://169.254.169.254",
            "https://user:pass@example.org",
            "https://example.org?secret",
            "file:///etc",
            "https://example.org:0",
        ] {
            assert!(Route::new("openai", url, "test", "fixture-key").is_err());
        }
        for url in [
            "https://example.org:9999",
            "http://127.0.0.1:1234",
            "http://[::1]",
            "http://100.64.0.1",
            "http://192.168.1.1",
        ] {
            assert!(Route::new("openai", url, "test", "fixture-key").is_ok());
        }
        assert!(Route::new("bedrock", "https://example.org", "test", "fixture-key").is_err());
        assert!(Route::new("openai", "https://example.org", "test", "x\nEVIL=yes").is_err());
        for bad in ["../secret", "x//y", "combo:", "-flag", "x:--help"] {
            assert!(!models::valid(ChatEngine::OpenClaude, bad));
        }
    }

    #[test]
    fn short_keys_and_compatible_routes() {
        for kind in [
            "deepseek",
            "ollama",
            "lmstudio",
            "groq",
            "together",
            "fireworks",
            "openrouter",
        ] {
            for key in ["", "local", "dummy", "none"] {
                assert!(Route::new(kind, "http://localhost:1234/v1", "local-model", key).is_ok());
            }
        }
        for kind in [
            "bedrock",
            "vertex",
            "gemini",
            "anthropic",
            "github",
            "chatgpt-plan",
        ] {
            assert!(
                Route::new(kind, "https://example.org", "model", "long-secret-fixture").is_err()
            );
        }
        assert!(Route::new("openai", "https://example.org", "model", "").is_err());
        assert!(Route::new(
            "openai",
            "https://example.org",
            "long-secret-fixture",
            "long-secret-fixture"
        )
        .is_err());
        assert!(Route::new("openai", "http://router.tailnet.ts.net:8088", "local", "").is_ok());
    }

    #[test]
    fn metadata_invalidates_views_but_send_always_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let path = home.join(".openclaude.json");
        let write = |path: &Path, model: &str| {
            fs::write(path,json!({"providerProfiles":[{"name":"Local","provider":"lmstudio","id":"one","model":model,"baseUrl":"http://localhost:1234/v1"}]}).to_string()).unwrap()
        };
        let mut slot = None;
        assert!(cached(home, None, &mut slot).unwrap().is_none());
        write(&path, "first");
        assert_eq!(
            cached(home, None, &mut slot).unwrap().unwrap().model,
            "first"
        );
        slot.as_mut()
            .unwrap()
            .view
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap()
            .model = "hit".into();
        assert_eq!(cached(home, None, &mut slot).unwrap().unwrap().model, "hit");
        assert_eq!(load(home, None).unwrap().unwrap().model, "first");
        let next = home.join("next");
        write(&next, "other");
        fs::rename(next, &path).unwrap();
        assert_eq!(
            cached(home, None, &mut slot).unwrap().unwrap().model,
            "other"
        );
        fs::write(&path, b"{").unwrap();
        assert!(cached(home, None, &mut slot).is_err());
        write(&path, "recovered");
        assert_eq!(
            cached(home, None, &mut slot).unwrap().unwrap().model,
            "recovered"
        );
    }
}
