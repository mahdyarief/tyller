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

pub(super) fn project(entry: &Value, group: usize) -> Value {
    let mut shown = json!({"group":group});
    let mut present = Vec::new();
    for field in ["command", "args", "url", "env", "headers", "cwd"] {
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
    shown["transport"] = json!(if entry.get("url").is_some() {
        "http"
    } else {
        "stdio"
    });
    shown["other"] = json!(entry
        .as_object()
        .is_some_and(|obj| obj.len() > present.len()));
    shown
}
