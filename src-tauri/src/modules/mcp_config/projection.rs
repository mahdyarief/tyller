use super::*;
use std::sync::OnceLock;

pub(super) fn revision(root: &Path, file: &str, bytes: Option<&[u8]>) -> Result<String, String> {
    static KEY: OnceLock<Option<[u8; 32]>> = OnceLock::new();
    let key = KEY
        .get_or_init(|| {
            let mut key = [0; 32];
            getrandom::fill(&mut key).ok()?;
            Some(key)
        })
        .as_ref()
        .ok_or("Cannot issue a revision")?;
    let mut digest = Sha256::new();
    digest.update(key);
    for value in [
        root.as_os_str().as_encoded_bytes(),
        file.as_bytes(),
        bytes.unwrap_or_default(),
    ] {
        digest.update(value.len().to_le_bytes());
        digest.update(value);
    }
    digest.update([u8::from(bytes.is_some())]);
    Ok(format!("{:x}", digest.finalize()))
}

pub(super) fn origin(value: &Value) -> Option<String> {
    let url = reqwest::Url::parse(value.as_str()?).ok()?;
    if !matches!(url.scheme(), "https" | "http") {
        return None;
    }
    Some(url.origin().ascii_serialization())
}

fn transport(entry: &Value) -> &'static str {
    if entry["type"] == "sse" {
        "sse"
    } else if entry.get("url").is_some() {
        "http"
    } else {
        "stdio"
    }
}

const FIELDS: [&str; 6] = ["command", "args", "url", "env", "headers", "cwd"];

fn differences(a: &Value, b: &Value) -> Vec<String> {
    let mut fields = Vec::new();
    if transport(a) != transport(b) {
        fields.push("transport".to_owned());
    }
    for key in FIELDS {
        if a.get(key) == b.get(key) {
            continue;
        }
        if !matches!(key, "env" | "headers") {
            fields.push(key.into());
            continue;
        }
        let keys = a[key]
            .as_object()
            .into_iter()
            .chain(b[key].as_object())
            .flat_map(|map| map.keys())
            .collect::<std::collections::BTreeSet<_>>();
        let mut hidden = keys.is_empty();
        for name in keys {
            if a[key].get(name) == b[key].get(name) {
                continue;
            }
            if merge::valid_name(name) {
                fields.push(format!("{key}.{name}"));
            } else {
                hidden = true;
            }
        }
        if hidden {
            fields.push(key.into());
        }
    }
    let other = |entry: &Value, peer: &Value| {
        entry.as_object().is_some_and(|map| {
            map.iter().any(|(key, value)| {
                !FIELDS.contains(&key.as_str()) && key != "type" && peer.get(key) != Some(value)
            })
        })
    };
    if other(a, b) || other(b, a) {
        fields.push("other".into());
    }
    fields
}

pub(super) fn compare(files: &mut [Value], groups: &[Value]) {
    let mut variants =
        std::collections::BTreeMap::<String, std::collections::BTreeSet<usize>>::new();
    for file in files.iter() {
        if let Some(servers) = file["servers"].as_object() {
            for (name, entry) in servers {
                if let Some(group) = entry["group"].as_u64() {
                    variants
                        .entry(name.clone())
                        .or_default()
                        .insert(group as usize);
                }
            }
        }
    }
    for file in files {
        if let Some(servers) = file["servers"].as_object_mut() {
            for (name, entry) in servers {
                let Some(group) = entry["group"].as_u64().map(|v| v as usize) else {
                    continue;
                };
                let mut changed = Map::new();
                for &other in &variants[name] {
                    if group != other {
                        changed.insert(
                            other.to_string(),
                            json!(differences(&groups[group], &groups[other])),
                        );
                    }
                }
                if !changed.is_empty() {
                    entry["differences"] = Value::Object(changed);
                }
            }
        }
    }
}

pub(super) fn project(entry: &Value, group: usize) -> Value {
    let mut shown = json!({"group":group});
    let mut present = Vec::new();
    for field in FIELDS {
        if entry.get(field).is_some() {
            present.push(field);
        }
    }
    shown["present"] = json!(present);
    if let Some(url) = origin(&entry["url"]) {
        shown["url"] = json!(url);
    }
    if let Some(command) = entry["command"].as_str().filter(|c| {
        matches!(
            *c,
            "npx"
                | "node"
                | "deno"
                | "python"
                | "python3"
                | "uvx"
                | "docker"
                | "bun"
                | "npm"
                | "pnpm"
                | "go"
                | "java"
        )
    }) {
        shown["command"] = json!(command);
    }
    shown["transport"] = json!(transport(entry));
    shown["other"] = json!(entry.as_object().is_some_and(|obj| obj
        .keys()
        .any(|key| !FIELDS.contains(&key.as_str()) && key != "type")));
    shown
}
