use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs;
use std::path::Path;

const LEGACY_SESSIONS: &str = "terax-ai-sessions.json";
const LEGACY_BACKUP: &str = "terax-ai-sessions.before-message-files.json";
const LEGACY_AGENTS: &str = "terax-ai-agents.json";
const LEGACY_SNIPPETS: &str = "terax-ai-snippets.json";
const LEGACY_TODOS: &str = "terax-ai-todos.json";
const CONVERSATIONS_DIR: &str = "conversations";

const KNOWN_ROOT_FILES: &[&str] = &[
    LEGACY_SESSIONS,
    LEGACY_BACKUP,
    LEGACY_AGENTS,
    LEGACY_SNIPPETS,
    LEGACY_TODOS,
];

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn is_sensitive_root_name(name: &str) -> bool {
    name.starts_with("terax-settings")
        || name.starts_with("tyller-settings")
        || name.starts_with("secrets")
}

mod files;
use files::{prepare_output, source_kind, write_private, SourceKind};
#[derive(Default)]
struct Manifest {
    conversations: Vec<Value>,
    conflicts: Vec<Value>,
    damaged: Vec<Value>,
    future: Vec<Value>,
    backups: Vec<Value>,
    legacy: Vec<Value>,
    skipped: Vec<Value>,
    warnings: Vec<String>,
}

impl Manifest {
    fn skip(&mut self, source: impl Into<String>, reason: impl Into<String>) {
        self.skipped.push(json!({
            "source": source.into(),
            "reason": reason.into(),
        }));
    }
}

mod conversations;
use conversations::{process_conversations, FileStates};
fn process_session_store(
    source: &Path,
    output: &Path,
    manifest: &mut Manifest,
    store_messages: &mut BTreeMap<String, Value>,
) -> Result<(), String> {
    let rel = LEGACY_SESSIONS;
    let path = source.join(rel);
    match source_kind(&path)? {
        SourceKind::Missing => return Ok(()),
        SourceKind::Symlink => {
            manifest.skip(rel, "symlink skipped");
            return Ok(());
        }
        SourceKind::File => {}
        SourceKind::Dir | SourceKind::Other => {
            manifest.skip(rel, "not a regular file");
            return Ok(());
        }
    }
    let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let value: Value = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            let out = format!("damaged/{rel}");
            write_private(output, &out, &bytes)?;
            manifest.damaged.push(json!({
                "source": rel,
                "output": out,
                "reason": format!("invalid JSON: {error}"),
            }));
            return Ok(());
        }
    };
    let Value::Object(mut object) = value else {
        let out = format!("damaged/{rel}");
        write_private(output, &out, &bytes)?;
        manifest.damaged.push(json!({
            "source": rel,
            "output": out,
            "reason": "legacy session store is not a JSON object",
        }));
        return Ok(());
    };
    let mut message_keys: Vec<String> = object
        .keys()
        .filter(|key| key.starts_with("messages:"))
        .cloned()
        .collect();
    message_keys.sort();
    let mut invalid_messages = BTreeMap::new();
    for key in message_keys {
        let Some(message_value) = object.remove(&key) else {
            continue;
        };
        let id = &key["messages:".len()..];
        if !valid_id(id) {
            manifest.skip(
                format!("{rel}#{key}"),
                "invalid conversation id preserved separately in damaged/invalid-ids.json",
            );
            invalid_messages.insert(key, message_value);
            continue;
        }
        if message_value.is_array() {
            store_messages.insert(id.to_string(), message_value);
        } else {
            let out = format!("damaged/legacy-store/messages-{id}.json");
            let encoded = serde_json::to_vec(&message_value)
                .map_err(|error| format!("encode legacy message entry: {error}"))?;
            write_private(output, &out, &encoded)?;
            manifest.damaged.push(json!({
                "source": format!("{rel}#{key}"),
                "output": out,
                "reason": "legacy store messages entry is not a JSON array",
            }));
        }
    }
    if !invalid_messages.is_empty() {
        let out = "damaged/invalid-ids.json";
        let bytes = serde_json::to_vec(&invalid_messages).map_err(|e| e.to_string())?;
        write_private(output, out, &bytes)?;
        manifest
            .damaged
            .push(json!({"source":rel, "output":out, "reason":"invalid ids"}));
    }
    let metadata = Value::Object(object);
    let encoded = serde_json::to_vec_pretty(&metadata)
        .map_err(|error| format!("encode legacy session metadata: {error}"))?;
    let out = "legacy/sessions.json";
    write_private(output, out, &encoded)?;
    manifest.legacy.push(json!({
        "source": rel,
        "output": out,
        "kind": "sessions-metadata",
    }));
    Ok(())
}

fn process_legacy_json_file(
    source: &Path,
    output: &Path,
    manifest: &mut Manifest,
    name: &'static str,
    kind: &'static str,
) -> Result<(), String> {
    let path = source.join(name);
    match source_kind(&path)? {
        SourceKind::Missing => return Ok(()),
        SourceKind::Symlink => {
            manifest.skip(name, "symlink skipped");
            return Ok(());
        }
        SourceKind::File => {}
        SourceKind::Dir | SourceKind::Other => {
            manifest.skip(name, "not a regular file");
            return Ok(());
        }
    }
    let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    if serde_json::from_slice::<Value>(&bytes).is_ok() {
        let out = format!("legacy/{name}");
        write_private(output, &out, &bytes)?;
        manifest.legacy.push(json!({
            "source": name,
            "output": out,
            "kind": kind,
        }));
    } else {
        let out = format!("damaged/{name}");
        write_private(output, &out, &bytes)?;
        manifest.damaged.push(json!({
            "source": name,
            "output": out,
            "reason": "invalid JSON",
        }));
    }
    Ok(())
}

fn process_backup_file(
    source: &Path,
    output: &Path,
    manifest: &mut Manifest,
    name: &'static str,
    kind: &'static str,
) -> Result<(), String> {
    let path = source.join(name);
    match source_kind(&path)? {
        SourceKind::Missing => return Ok(()),
        SourceKind::Symlink => {
            manifest.skip(name, "symlink skipped");
            return Ok(());
        }
        SourceKind::File => {}
        SourceKind::Dir | SourceKind::Other => {
            manifest.skip(name, "not a regular file");
            return Ok(());
        }
    }
    let bytes = fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
    let out = format!("backups/{name}");
    write_private(output, &out, &bytes)?;
    manifest.backups.push(json!({
        "source": name,
        "output": out,
        "kind": kind,
    }));
    Ok(())
}

fn merge_conversations(
    output: &Path,
    manifest: &mut Manifest,
    mut states: FileStates,
    mut store_messages: BTreeMap<String, Value>,
) -> Result<(), String> {
    let mut ids: BTreeSet<String> = BTreeSet::new();
    ids.extend(states.valid.keys().cloned());
    ids.extend(states.non_valid.keys().cloned());
    ids.extend(store_messages.keys().cloned());
    for id in ids {
        let file = states.valid.remove(&id);
        let store = store_messages.remove(&id);
        let non_valid = states.non_valid.get(&id).cloned();
        match (file, store, non_valid) {
            (Some(file), Some(store), _) => {
                if file.messages == store {
                    let out = format!("sessions/{id}.json");
                    write_private(output, &out, &file.bytes)?;
                    manifest.conversations.push(json!({
                        "id": id,
                        "source": file.rel,
                        "output": out,
                        "format": file.format,
                        "deduplicatedLegacyStoreEntry": true,
                    }));
                } else {
                    let file_out = format!("conflicts/{id}/conversation-file.json");
                    let store_out = format!("conflicts/{id}/store-messages.json");
                    let store_bytes = serde_json::to_vec(&store)
                        .map_err(|error| format!("encode legacy store messages: {error}"))?;
                    write_private(output, &file_out, &file.bytes)?;
                    write_private(output, &store_out, &store_bytes)?;
                    manifest.conflicts.push(json!({
                        "id": id.clone(),
                        "conversationFile": file_out,
                        "storeMessages": store_out,
                    }));
                    manifest.warnings.push(format!(
                        "conflict for conversation {id}: legacy store messages differ from the conversation file; both preserved separately"
                    ));
                }
            }
            (Some(file), None, _) => {
                let out = format!("sessions/{id}.json");
                write_private(output, &out, &file.bytes)?;
                manifest.conversations.push(json!({
                    "id": id,
                    "source": file.rel,
                    "output": out,
                    "format": file.format,
                }));
            }
            (None, Some(store), Some(reason)) => {
                let out = format!("sessions/{id}.json");
                let bytes = serde_json::to_vec(&store)
                    .map_err(|error| format!("encode legacy store messages: {error}"))?;
                write_private(output, &out, &bytes)?;
                manifest.conversations.push(json!({
                    "id": id.clone(),
                    "source": format!("{LEGACY_SESSIONS}#messages:{id}"),
                    "output": out.clone(),
                    "format": "legacy-store-array",
                }));
                manifest.warnings.push(format!(
                    "conversation {id}: conversation file was preserved separately as {reason}; legacy store messages exported to {out}"
                ));
            }
            (None, Some(store), None) => {
                let out = format!("sessions/{id}.json");
                let bytes = serde_json::to_vec(&store)
                    .map_err(|error| format!("encode legacy store messages: {error}"))?;
                write_private(output, &out, &bytes)?;
                manifest.conversations.push(json!({
                    "id": id,
                    "source": format!("{LEGACY_SESSIONS}#messages:{id}"),
                    "output": out,
                    "format": "legacy-store-array",
                }));
            }
            (None, None, _) => {}
        }
    }
    Ok(())
}

fn export_legacy(source: &Path, output: &Path) -> Result<Value, String> {
    let source_metadata = fs::symlink_metadata(source)
        .map_err(|error| format!("cannot inspect source {}: {error}", source.display()))?;
    if source_metadata.file_type().is_symlink() {
        return Err(format!("source {} must not be a symlink", source.display()));
    }
    if !source_metadata.file_type().is_dir() {
        return Err(format!("source {} must be a directory", source.display()));
    }
    prepare_output(source, output)?;

    let mut manifest = Manifest::default();
    manifest.warnings.push(
        "output contains private user data; keep the output directory private and review before sharing"
            .into(),
    );

    let mut root_names: Vec<std::ffi::OsString> = Vec::new();
    for entry in
        fs::read_dir(source).map_err(|error| format!("read {}: {error}", source.display()))?
    {
        let entry = entry.map_err(|error| format!("read {}: {error}", source.display()))?;
        root_names.push(entry.file_name());
    }
    root_names.sort();

    let mut states = FileStates::default();
    process_conversations(source, output, &mut manifest, &mut states)?;

    let mut store_messages = BTreeMap::new();
    process_session_store(source, output, &mut manifest, &mut store_messages)?;
    process_legacy_json_file(source, output, &mut manifest, LEGACY_AGENTS, "personas")?;
    process_legacy_json_file(source, output, &mut manifest, LEGACY_SNIPPETS, "snippets")?;
    process_legacy_json_file(source, output, &mut manifest, LEGACY_TODOS, "todos")?;
    process_backup_file(
        source,
        output,
        &mut manifest,
        LEGACY_BACKUP,
        "pre-migration-backup",
    )?;

    merge_conversations(output, &mut manifest, states, store_messages)?;

    for name_os in root_names {
        let Some(name) = name_os.to_str() else {
            manifest.skip(
                "<non-utf8 source entry>",
                "non-UTF-8 file name in source root",
            );
            continue;
        };
        if name == CONVERSATIONS_DIR || KNOWN_ROOT_FILES.contains(&name) {
            continue;
        }
        if is_sensitive_root_name(name) {
            manifest.skip(name, "excluded sensitive settings/secrets file");
            manifest
                .warnings
                .push(format!("excluded sensitive file: {name}"));
        } else {
            manifest.skip(name, "not part of legacy AI export allowlist");
        }
    }

    let manifest_value = json!({
        "format": "tyller-legacy-private-export",
        "version": 1,
        "privacy": "Private local export. Contains personal conversation content; no settings or secrets files were read or copied. Keep this directory private.",
        "conversations": manifest.conversations,
        "conflicts": manifest.conflicts,
        "damaged": manifest.damaged,
        "future": manifest.future,
        "backups": manifest.backups,
        "legacy": manifest.legacy,
        "skipped": manifest.skipped,
        "warnings": manifest.warnings,
    });
    let bytes = serde_json::to_vec_pretty(&manifest_value)
        .map_err(|error| format!("encode manifest: {error}"))?;
    write_private(output, "manifest.json", &bytes)?;
    Ok(manifest_value)
}

pub fn run_cli(args: &[OsString]) -> Result<String, String> {
    if args.len() != 2 {
        return Err(
            "usage: export_legacy <isolated-legacy-copy-dir> <fresh-private-output-dir>".into(),
        );
    }
    let source = Path::new(&args[0]);
    let output = Path::new(&args[1]);
    let manifest = export_legacy(source, output)?;
    let count = |key: &str| {
        manifest
            .get(key)
            .and_then(Value::as_array)
            .map_or(0, Vec::len)
    };
    Ok(format!(
        "exported {} conversations, {} conflicts, {} damaged, {} future, {} backups, {} legacy files, {} skipped; manifest: {}",
        count("conversations"),
        count("conflicts"),
        count("damaged"),
        count("future"),
        count("backups"),
        count("legacy"),
        count("skipped"),
        output.join("manifest.json").display(),
    ))
}

#[cfg(test)]
mod tests;
