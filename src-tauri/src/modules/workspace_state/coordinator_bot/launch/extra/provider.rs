//! Read only the host's OpenClaude settings. A Space must never select the
//! destination by planting a legacy .openclaude-profile.json in its cwd.
use super::super::super::{registry::models, ChatModel};
use super::*;
use serde_json::Value;
use std::{io::Read, net::IpAddr, os::unix::fs::OpenOptionsExt};

pub(super) struct Route {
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
        if !matches!(kind, "openai" | "custom" | "openrouter")
            || !models::valid(ChatEngine::OpenClaude, model)
            || !base.username().is_empty()
            || base.password().is_some()
            || base.query().is_some()
            || base.fragment().is_some()
            || base.port() == Some(0)
            || !(base.scheme() == "https" || base.scheme() == "http" && local(host))
            || key.is_empty()
            || key.len() > 4096
            || !key
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b'"' | b'\'' | b'\\'))
            || model.contains(key)
            || url.contains(key)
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

    pub(super) fn stage(&self, root: &Path) -> io::Result<()> {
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
                        && field(row, "provider") != "gemini-vertex"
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
                    && !name.contains(&route.key)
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

pub(super) fn active(home: &Path) -> Result<Option<Route>, ()> {
    load(
        home,
        std::env::var_os("OPENCLAUDE_CONFIG_DIR")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from),
    )
}

pub(in super::super::super) fn model() -> Result<Option<ChatModel>, ()> {
    Ok(
        active(&dirs::home_dir().ok_or(())?)?.map(|route| ChatModel {
            id: route.model.clone(),
            label: route.model,
        }),
    )
}

pub(in super::super::super) fn label() -> String {
    match dirs::home_dir().ok_or(()).and_then(|home| active(&home)) {
        Ok(Some(route)) => return format!("OpenClaude · {}", route.name),
        Ok(None) => "OpenClaude · Anthropic",
        Err(()) => "OpenClaude · Unsupported or invalid provider",
    }
    .into()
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
            "http://example.org",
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
}
