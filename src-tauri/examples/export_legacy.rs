//! Offline one-time private export of an explicit, isolated legacy Terax AI copy.
//!
//! Usage: `export_legacy <isolated-legacy-copy-dir> <fresh-private-output-dir>`
//!
//! Reads only the given source copy (never a live app data directory), never
//! deletes anything, never follows symlinks, and never reads `terax-settings*`, `tyller-settings*`
//! or `secrets*`. The output must not exist yet; on unix it is created 0700
//! with files 0600. Other platforms fail closed.

#[cfg(not(unix))]
fn main() {
    eprintln!("export_legacy: unsupported OS; refusing to export (unix only)");
    std::process::exit(1);
}

#[cfg(unix)]
fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    match export::run_cli(&args) {
        Ok(summary) => println!("{summary}"),
        Err(error) => {
            eprintln!("export_legacy: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(unix)]
mod export {
    use serde_json::{json, Value};
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::OsString;
    use std::fs::{self, OpenOptions};
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
    use std::path::{Path, PathBuf};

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

    enum SourceKind {
        Missing,
        Symlink,
        Dir,
        File,
        Other,
    }

    fn source_kind(path: &Path) -> Result<SourceKind, String> {
        match fs::symlink_metadata(path) {
            Ok(metadata) => {
                let file_type = metadata.file_type();
                Ok(if file_type.is_symlink() {
                    SourceKind::Symlink
                } else if file_type.is_dir() {
                    SourceKind::Dir
                } else if file_type.is_file() {
                    SourceKind::File
                } else {
                    SourceKind::Other
                })
            }
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(SourceKind::Missing),
            Err(error) => Err(format!("cannot inspect {}: {error}", path.display())),
        }
    }

    fn validate_rel(rel: &str) -> Result<(), String> {
        if rel.is_empty() {
            return Err("empty output path".into());
        }
        for part in rel.split('/') {
            if part.is_empty()
                || part == "."
                || part == ".."
                || part.contains('\\')
                || part.contains('\0')
            {
                return Err(format!("invalid output path {rel:?}"));
            }
        }
        Ok(())
    }

    fn private_dir_all(root: &Path, rel: &str) -> Result<PathBuf, String> {
        validate_rel(rel)?;
        let mut current = root.to_path_buf();
        for part in rel.split('/') {
            current.push(part);
            match fs::DirBuilder::new().mode(0o700).create(&current) {
                Ok(()) => {
                    fs::set_permissions(&current, fs::Permissions::from_mode(0o700))
                        .map_err(|error| format!("chmod {}: {error}", current.display()))?;
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                    let metadata = fs::symlink_metadata(&current)
                        .map_err(|error| format!("inspect {}: {error}", current.display()))?;
                    if !metadata.file_type().is_dir() || metadata.file_type().is_symlink() {
                        return Err(format!("output path conflict at {}", current.display()));
                    }
                }
                Err(error) => {
                    return Err(format!("create directory {}: {error}", current.display()));
                }
            }
        }
        Ok(current)
    }

    fn write_private(root: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
        validate_rel(rel)?;
        let (dir, file_name) = match rel.rsplit_once('/') {
            Some((dir_rel, file_name)) => (private_dir_all(root, dir_rel)?, file_name),
            None => (root.to_path_buf(), rel),
        };
        let path = dir.join(file_name);
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).mode(0o600);
        let mut file = options
            .open(&path)
            .map_err(|error| format!("create {}: {error}", path.display()))?;
        file.write_all(bytes)
            .map_err(|error| format!("write {}: {error}", path.display()))?;
        file.sync_all()
            .map_err(|error| format!("sync {}: {error}", path.display()))?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))
            .map_err(|error| format!("chmod {}: {error}", path.display()))?;
        Ok(())
    }

    fn prepare_output(source: &Path, output: &Path) -> Result<(), String> {
        if output.as_os_str().is_empty() {
            return Err("output path is empty".into());
        }
        match fs::symlink_metadata(output) {
            Ok(_) => {
                return Err(format!(
                    "output {} already exists; refusing to overwrite",
                    output.display()
                ));
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!(
                    "cannot inspect output {}: {error}",
                    output.display()
                ))
            }
        }
        let parent = output
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .ok_or("output needs an existing parent directory")?;
        let parent_metadata = fs::metadata(parent)
            .map_err(|error| format!("output parent {}: {error}", parent.display()))?;
        if !parent_metadata.is_dir() {
            return Err(format!(
                "output parent {} is not a directory",
                parent.display()
            ));
        }
        let source_canonical =
            fs::canonicalize(source).map_err(|error| format!("canonicalize source: {error}"))?;
        let parent_canonical = fs::canonicalize(parent)
            .map_err(|error| format!("canonicalize output parent: {error}"))?;
        let file_name = output
            .file_name()
            .ok_or("output must end with a directory name")?;
        if parent_canonical
            .join(file_name)
            .starts_with(&source_canonical)
        {
            return Err("output must be outside the source copy directory".into());
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(output)
            .map_err(|error| format!("create output dir {}: {error}", output.display()))?;
        fs::set_permissions(output, fs::Permissions::from_mode(0o700))
            .map_err(|error| format!("chmod output dir: {error}"))?;
        Ok(())
    }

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

    enum ConversationClass {
        Valid {
            format: &'static str,
            messages: Value,
        },
        Future {
            version: i64,
        },
        Damaged {
            reason: String,
        },
    }

    struct ConvFile {
        rel: String,
        bytes: Vec<u8>,
        format: &'static str,
        messages: Value,
    }

    #[derive(Default)]
    struct FileStates {
        valid: BTreeMap<String, ConvFile>,
        non_valid: BTreeMap<String, String>,
    }

    fn classify_conversation_value(value: Value) -> ConversationClass {
        match value {
            Value::Array(items) => ConversationClass::Valid {
                format: "json-array",
                messages: Value::Array(items),
            },
            Value::Object(object) => {
                let version = object.get("version").and_then(Value::as_i64);
                match version {
                    Some(version) if version > 2 => ConversationClass::Future { version },
                    Some(2) => match object.get("messages") {
                        Some(messages @ Value::Array(_)) => ConversationClass::Valid {
                            format: "versioned-v2",
                            messages: messages.clone(),
                        },
                        _ => ConversationClass::Damaged {
                            reason: "version 2 conversation is missing a messages array".into(),
                        },
                    },
                    Some(version) => ConversationClass::Damaged {
                        reason: format!("unsupported conversation version {version}"),
                    },
                    None => ConversationClass::Damaged {
                        reason: "conversation object has no valid version".into(),
                    },
                }
            }
            _ => ConversationClass::Damaged {
                reason: "conversation file is not a JSON array or object".into(),
            },
        }
    }

    enum ConvName {
        Conversation(String),
        Backup(&'static str),
        InvalidId,
        Other,
    }

    fn parse_conversation_name(name: &str) -> ConvName {
        let Some(rest) = name.strip_prefix("session-") else {
            return ConvName::Other;
        };
        for (suffix, kind) in [
            (".json.v1.bak", "v1-backup"),
            (".json.bak", "previous-version"),
            (".json.corrupt", "quarantined-corrupt"),
        ] {
            if let Some(id) = rest.strip_suffix(suffix) {
                return if valid_id(id) {
                    ConvName::Backup(kind)
                } else {
                    ConvName::InvalidId
                };
            }
        }
        if let Some(id) = rest.strip_suffix(".json") {
            return if valid_id(id) {
                ConvName::Conversation(id.to_string())
            } else {
                ConvName::InvalidId
            };
        }
        ConvName::Other
    }

    fn process_conversations(
        source: &Path,
        output: &Path,
        manifest: &mut Manifest,
        states: &mut FileStates,
    ) -> Result<(), String> {
        let dir = source.join(CONVERSATIONS_DIR);
        match source_kind(&dir)? {
            SourceKind::Missing => return Ok(()),
            SourceKind::Symlink => {
                manifest.skip(format!("{CONVERSATIONS_DIR}/"), "symlink directory skipped");
                return Ok(());
            }
            SourceKind::Dir => {}
            SourceKind::File | SourceKind::Other => {
                manifest.skip(format!("{CONVERSATIONS_DIR}/"), "not a directory");
                return Ok(());
            }
        }
        let mut entries = Vec::new();
        for entry in
            fs::read_dir(&dir).map_err(|error| format!("read {}: {error}", dir.display()))?
        {
            let entry = entry.map_err(|error| format!("read {}: {error}", dir.display()))?;
            entries.push(entry.file_name());
        }
        entries.sort();
        for name_os in entries {
            let Some(name) = name_os.to_str() else {
                manifest.skip(
                    format!("{CONVERSATIONS_DIR}/<non-utf8>"),
                    "non-UTF-8 file name",
                );
                continue;
            };
            let rel = format!("{CONVERSATIONS_DIR}/{name}");
            let path = dir.join(name);
            match source_kind(&path)? {
                SourceKind::File => {}
                SourceKind::Symlink => {
                    manifest.skip(rel, "symlink skipped");
                    continue;
                }
                SourceKind::Missing => continue,
                SourceKind::Dir | SourceKind::Other => {
                    manifest.skip(rel, "not a regular file");
                    continue;
                }
            }
            match parse_conversation_name(name) {
                ConvName::Conversation(id) => {
                    let bytes = fs::read(&path)
                        .map_err(|error| format!("read {}: {error}", path.display()))?;
                    match serde_json::from_slice::<Value>(&bytes) {
                        Ok(value) => match classify_conversation_value(value) {
                            ConversationClass::Valid { format, messages } => {
                                states.valid.insert(
                                    id,
                                    ConvFile {
                                        rel,
                                        bytes,
                                        format,
                                        messages,
                                    },
                                );
                            }
                            ConversationClass::Future { version } => {
                                let out = format!("future/{rel}");
                                write_private(output, &out, &bytes)?;
                                manifest.future.push(json!({
                                    "source": rel,
                                    "output": out,
                                    "version": version,
                                }));
                                states
                                    .non_valid
                                    .insert(id, format!("future conversation version {version}"));
                            }
                            ConversationClass::Damaged { reason } => {
                                let out = format!("damaged/{rel}");
                                write_private(output, &out, &bytes)?;
                                manifest.damaged.push(json!({
                                    "source": rel.clone(),
                                    "output": out,
                                    "reason": reason.clone(),
                                }));
                                states.non_valid.insert(id, format!("damaged: {reason}"));
                            }
                        },
                        Err(error) => {
                            let out = format!("damaged/{rel}");
                            write_private(output, &out, &bytes)?;
                            manifest.damaged.push(json!({
                                "source": rel,
                                "output": out,
                                "reason": format!("invalid JSON: {error}"),
                            }));
                            states
                                .non_valid
                                .insert(id, format!("damaged: invalid JSON ({error})"));
                        }
                    }
                }
                ConvName::Backup(kind) => {
                    let bytes = fs::read(&path)
                        .map_err(|error| format!("read {}: {error}", path.display()))?;
                    let out = format!("backups/{rel}");
                    write_private(output, &out, &bytes)?;
                    manifest.backups.push(json!({
                        "source": rel,
                        "output": out,
                        "kind": kind,
                    }));
                }
                ConvName::InvalidId => {
                    manifest.skip(rel, "invalid conversation id in file name");
                }
                ConvName::Other => {
                    manifest.skip(rel, "unexpected file name in conversations directory");
                }
            }
        }
        Ok(())
    }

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
    mod tests {
        use super::*;
        use serde_json::{json, Value};
        use std::ffi::OsString;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;
        use std::path::{Path, PathBuf};
        use std::sync::atomic::{AtomicU64, Ordering};

        static COUNTER: AtomicU64 = AtomicU64::new(0);

        struct TempCase {
            dir: PathBuf,
        }

        impl TempCase {
            fn new(tag: &str) -> Self {
                let id = COUNTER.fetch_add(1, Ordering::SeqCst);
                let dir = std::env::temp_dir().join(format!(
                    "tyller-export-legacy-test-{tag}-{}-{id}",
                    std::process::id()
                ));
                let _ = fs::remove_dir_all(&dir);
                fs::create_dir_all(&dir).unwrap();
                Self { dir }
            }

            fn path(&self, name: &str) -> PathBuf {
                self.dir.join(name)
            }
        }

        impl Drop for TempCase {
            fn drop(&mut self) {
                // Cleans only this synthetic test temp dir; never touches user data.
                let _ = fs::remove_dir_all(&self.dir);
            }
        }

        fn source_and_output(case: &TempCase) -> (PathBuf, PathBuf) {
            let source = case.path("legacy-copy");
            let output = case.path("private-export");
            fs::create_dir_all(&source).unwrap();
            (source, output)
        }

        fn write_file(path: &Path, bytes: &[u8]) {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(path, bytes).unwrap();
        }

        fn mode_of(path: &Path) -> u32 {
            fs::metadata(path).unwrap().permissions().mode() & 0o777
        }

        fn collect_bytes(dir: &Path) -> Vec<u8> {
            let mut bytes = Vec::new();
            let mut stack = vec![dir.to_path_buf()];
            while let Some(current) = stack.pop() {
                for entry in fs::read_dir(&current).unwrap() {
                    let path = entry.unwrap().path();
                    if fs::symlink_metadata(&path).unwrap().is_dir() {
                        stack.push(path);
                    } else {
                        bytes.extend(fs::read(&path).unwrap());
                    }
                }
            }
            bytes
        }

        fn contains(haystack: &[u8], needle: &[u8]) -> bool {
            haystack
                .windows(needle.len())
                .any(|window| window == needle)
        }

        #[test]
        fn exports_valid_conversations_metadata_and_excludes_sensitive_settings() {
            let case = TempCase::new("valid");
            let (source, output) = source_and_output(&case);
            let store = json!({
                "sessions": [{"id": "s-one", "title": "One"}],
                "activeId": "s-one",
                "messages:s-one": [{"role": "user", "content": "hello from store"}],
                "messages:s-two": [{"role": "user", "content": "same conversation"}]
            });
            let store_bytes = serde_json::to_vec(&store).unwrap();
            write_file(&source.join("terax-ai-sessions.json"), &store_bytes);
            let versioned_bytes = br#"{
                "version": 2,
                "messages": [{"role": "user", "content": "same conversation"}]
            }"#
            .to_vec();
            write_file(
                &source.join("conversations/session-s-two.json"),
                &versioned_bytes,
            );
            let agents = br#"{"profiles":[{"id":"builtin:coder","name":"Coder"}]}"#;
            write_file(&source.join("terax-ai-agents.json"), agents);
            let snippets = br#"{"snippets":[{"id":"s1","handle":"echo","name":"Echo","description":"d","content":"echo hi"}]}"#;
            write_file(&source.join("terax-ai-snippets.json"), snippets);
            let todos = br#"{"todos:s-one":[{"id":"t1","title":"Todo","status":"pending"}]}"#;
            write_file(&source.join("terax-ai-todos.json"), todos);
            let settings = br#"{"apiKey":"SECRET-SETTING-VALUE"}"#;
            write_file(&source.join("terax-settings.json"), settings);
            write_file(&source.join("secrets.json"), br#"{"token":"SECRET-TOKEN"}"#);
            write_file(&source.join("notes.txt"), b"unrelated");

            let manifest = export_legacy(&source, &output).unwrap();

            assert_eq!(mode_of(&output), 0o700);
            assert_eq!(mode_of(&output.join("sessions")), 0o700);
            assert_eq!(mode_of(&output.join("manifest.json")), 0o600);
            assert_eq!(mode_of(&output.join("sessions/s-one.json")), 0o600);

            let exported_one: Value =
                serde_json::from_slice(&fs::read(output.join("sessions/s-one.json")).unwrap())
                    .unwrap();
            assert_eq!(
                exported_one,
                json!([{"role":"user","content":"hello from store"}])
            );
            assert_eq!(
                fs::read(output.join("sessions/s-two.json")).unwrap(),
                versioned_bytes
            );
            assert!(!output.join("conflicts").exists());

            let metadata: Value =
                serde_json::from_slice(&fs::read(output.join("legacy/sessions.json")).unwrap())
                    .unwrap();
            assert_eq!(metadata["sessions"][0]["title"], "One");
            assert_eq!(metadata["activeId"], "s-one");
            assert!(metadata.get("messages:s-one").is_none());
            assert!(metadata.get("messages:s-two").is_none());
            assert_eq!(
                fs::read(output.join("legacy/terax-ai-agents.json")).unwrap(),
                agents
            );
            assert_eq!(
                fs::read(output.join("legacy/terax-ai-snippets.json")).unwrap(),
                snippets
            );
            assert_eq!(
                fs::read(output.join("legacy/terax-ai-todos.json")).unwrap(),
                todos
            );

            let all_output = collect_bytes(&output);
            assert!(!contains(&all_output, b"SECRET-SETTING-VALUE"));
            assert!(!contains(&all_output, b"SECRET-TOKEN"));
            assert!(!output.join("legacy/terax-settings.json").exists());
            assert!(!output.join("damaged/terax-settings.json").exists());

            assert_eq!(
                fs::read(source.join("terax-settings.json")).unwrap(),
                settings
            );
            assert_eq!(
                fs::read(source.join("terax-ai-agents.json")).unwrap(),
                agents
            );
            assert_eq!(
                fs::read(source.join("terax-ai-sessions.json")).unwrap(),
                store_bytes
            );

            let skipped: Vec<&str> = manifest["skipped"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|entry| entry["source"].as_str())
                .collect();
            assert!(skipped.contains(&"terax-settings.json"));
            assert!(skipped.contains(&"secrets.json"));
            assert!(skipped.contains(&"notes.txt"));
            assert_eq!(manifest["conversations"].as_array().unwrap().len(), 2);
            let conv_two = manifest["conversations"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["id"] == "s-two")
                .unwrap();
            assert_eq!(conv_two["deduplicatedLegacyStoreEntry"], true);
        }

        #[test]
        fn preserves_conflicting_sources_separately_and_dedupes_equal_ones() {
            let case = TempCase::new("conflict");
            let (source, output) = source_and_output(&case);
            let store = json!({
                "sessions": [],
                "messages:c-one": [{"role": "user", "content": "from store"}],
                "messages:c-same": [{"role": "user", "content": "same"}]
            });
            write_file(
                &source.join("terax-ai-sessions.json"),
                &serde_json::to_vec(&store).unwrap(),
            );
            let conflict_bytes = br#"[{"role":"user","content":"from file"}]"#;
            write_file(
                &source.join("conversations/session-c-one.json"),
                conflict_bytes,
            );
            let same_bytes = br#"[
                {"role": "user", "content": "same"}
            ]"#;
            write_file(
                &source.join("conversations/session-c-same.json"),
                same_bytes,
            );

            let manifest = export_legacy(&source, &output).unwrap();

            assert!(!output.join("sessions/c-one.json").exists());
            assert_eq!(
                fs::read(output.join("conflicts/c-one/conversation-file.json")).unwrap(),
                conflict_bytes.to_vec()
            );
            let store_side: Value = serde_json::from_slice(
                &fs::read(output.join("conflicts/c-one/store-messages.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                store_side,
                json!([{"role": "user", "content": "from store"}])
            );
            assert_eq!(manifest["conflicts"].as_array().unwrap().len(), 1);
            assert_eq!(manifest["conflicts"][0]["id"], "c-one");
            assert!(manifest["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning
                    .as_str()
                    .unwrap()
                    .contains("conflict for conversation c-one")));

            assert!(!output.join("conflicts/c-same").exists());
            assert_eq!(
                fs::read(output.join("sessions/c-same.json")).unwrap(),
                same_bytes.to_vec()
            );
            assert_eq!(manifest["conversations"].as_array().unwrap().len(), 1);
            assert_eq!(
                manifest["conversations"][0]["deduplicatedLegacyStoreEntry"],
                true
            );
        }

        #[test]
        fn preserves_damaged_and_future_files_verbatim() {
            let case = TempCase::new("damaged");
            let (source, output) = source_and_output(&case);
            let bad_store = b"{not json";
            write_file(&source.join("terax-ai-sessions.json"), bad_store);
            let bad_conv = br#"{"version":2,"messages":"nope"}"#;
            write_file(&source.join("conversations/session-bad.json"), bad_conv);
            let bad_agents = b"{broken";
            write_file(&source.join("terax-ai-agents.json"), bad_agents);
            let future_bytes =
                br#"{"version":3,"messages":[{"role":"user","content":"new schema"}]}"#;
            write_file(
                &source.join("conversations/session-future-one.json"),
                future_bytes,
            );

            let manifest = export_legacy(&source, &output).unwrap();

            assert_eq!(
                fs::read(output.join("damaged/terax-ai-sessions.json")).unwrap(),
                bad_store.to_vec()
            );
            assert_eq!(
                fs::read(output.join("damaged/conversations/session-bad.json")).unwrap(),
                bad_conv.to_vec()
            );
            assert_eq!(
                fs::read(output.join("damaged/terax-ai-agents.json")).unwrap(),
                bad_agents.to_vec()
            );
            assert_eq!(
                fs::read(output.join("future/conversations/session-future-one.json")).unwrap(),
                future_bytes.to_vec()
            );
            assert!(!output.join("sessions").exists());
            assert!(!output.join("legacy").exists());
            assert_eq!(manifest["damaged"].as_array().unwrap().len(), 3);
            assert_eq!(manifest["future"].as_array().unwrap().len(), 1);
            assert_eq!(manifest["future"][0]["version"], 3);
        }

        #[test]
        fn rejects_bad_ids_and_preserves_non_array_message_entries() {
            let case = TempCase::new("ids");
            let (source, output) = source_and_output(&case);
            let store = json!({
                "sessions": [],
                "messages:good": [{"role": "user", "content": "ok"}],
                "messages:bad": {"unexpected": true},
                "messages:../escape": [],
                "messages:has space": []
            });
            write_file(
                &source.join("terax-ai-sessions.json"),
                &serde_json::to_vec(&store).unwrap(),
            );
            write_file(&source.join("conversations/session-bad!.json"), b"[]");

            let manifest = export_legacy(&source, &output).unwrap();

            let good: Value =
                serde_json::from_slice(&fs::read(output.join("sessions/good.json")).unwrap())
                    .unwrap();
            assert_eq!(good, json!([{"role": "user", "content": "ok"}]));
            let bad_entry: Value = serde_json::from_slice(
                &fs::read(output.join("damaged/legacy-store/messages-bad.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(bad_entry, json!({"unexpected": true}));
            assert!(!output.join("conversations/session-bad!.json").exists());
            assert!(!case.path("sessions").exists());
            assert_eq!(fs::read_dir(&case.dir).unwrap().count(), 2);

            let skipped: Vec<String> = manifest["skipped"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|entry| entry["source"].as_str().map(str::to_string))
                .collect();
            assert!(skipped
                .iter()
                .any(|source| source.contains("messages:../escape")));
            assert!(skipped
                .iter()
                .any(|source| source == "terax-ai-sessions.json#messages:has space"));
            assert!(skipped
                .iter()
                .any(|source| source == "conversations/session-bad!.json"));
            assert!(!skipped
                .iter()
                .any(|source| source == "terax-ai-sessions.json#messages:bad"));
            let recovered: Value =
                serde_json::from_slice(&fs::read(output.join("damaged/invalid-ids.json")).unwrap())
                    .unwrap();
            assert_eq!(
                recovered,
                json!({"messages:has space":[], "messages:../escape":[]})
            );
        }

        #[test]
        fn preserves_backups_and_quarantine_files() {
            let case = TempCase::new("backup");
            let (source, output) = source_and_output(&case);
            write_file(&source.join("conversations/session-a.json.bak"), b"old");
            write_file(
                &source.join("conversations/session-a.json.corrupt"),
                b"corrupt",
            );
            write_file(&source.join("conversations/session-a.json.v1.bak"), b"v1");
            let store_backup = b"{\"sessions\":[]}";
            write_file(
                &source.join("terax-ai-sessions.before-message-files.json"),
                store_backup,
            );

            let manifest = export_legacy(&source, &output).unwrap();

            assert_eq!(
                fs::read(output.join("backups/conversations/session-a.json.bak")).unwrap(),
                b"old".to_vec()
            );
            assert_eq!(
                fs::read(output.join("backups/conversations/session-a.json.corrupt")).unwrap(),
                b"corrupt".to_vec()
            );
            assert_eq!(
                fs::read(output.join("backups/conversations/session-a.json.v1.bak")).unwrap(),
                b"v1".to_vec()
            );
            assert_eq!(
                fs::read(output.join("backups/terax-ai-sessions.before-message-files.json"))
                    .unwrap(),
                store_backup.to_vec()
            );
            assert_eq!(manifest["backups"].as_array().unwrap().len(), 4);
            assert!(!output.join("sessions").exists());
            assert!(!output.join("damaged").exists());
        }

        #[test]
        fn refuses_symlinks_in_source_and_source_root() {
            let case = TempCase::new("symlink");
            let (source, output) = source_and_output(&case);
            let outside = case.path("outside-secret.txt");
            write_file(&outside, b"outside-secret");
            fs::create_dir_all(source.join("conversations")).unwrap();
            std::os::unix::fs::symlink(&outside, source.join("conversations/session-link.json"))
                .unwrap();
            std::os::unix::fs::symlink(&outside, source.join("terax-ai-sessions.json")).unwrap();
            let real_dir = case.path("real-source");
            fs::create_dir_all(&real_dir).unwrap();
            let linked_source = case.path("linked-source");
            std::os::unix::fs::symlink(&real_dir, &linked_source).unwrap();

            let manifest = export_legacy(&source, &output).unwrap();

            assert!(!output.join("sessions/link.json").exists());
            assert!(!output.join("legacy/sessions.json").exists());
            assert!(!contains(&collect_bytes(&output), b"outside-secret"));
            let skipped: Vec<&str> = manifest["skipped"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|entry| entry["source"].as_str())
                .collect();
            assert!(skipped.contains(&"conversations/session-link.json"));
            assert!(skipped.contains(&"terax-ai-sessions.json"));

            let second_output = case.path("private-export-two");
            let error = export_legacy(&linked_source, &second_output).unwrap_err();
            assert!(error.contains("symlink"));
            assert!(!second_output.exists());
        }

        #[test]
        fn refuses_existing_output_and_output_inside_source() {
            let case = TempCase::new("output");
            let (source, output) = source_and_output(&case);
            write_file(&output, b"existing-file");
            let error = export_legacy(&source, &output).unwrap_err();
            assert!(error.contains("already exists"));
            assert_eq!(fs::read(&output).unwrap(), b"existing-file");

            let inside = source.join("export-out");
            let error = export_legacy(&source, &inside).unwrap_err();
            assert!(error.contains("outside"));
            assert!(!inside.exists());

            let valid_output = case.path("private-export-ok");
            export_legacy(&source, &valid_output).unwrap();
            assert_eq!(mode_of(&valid_output), 0o700);
        }

        #[test]
        fn keeps_store_messages_when_conversation_file_is_future() {
            let case = TempCase::new("future-store");
            let (source, output) = source_and_output(&case);
            let store = json!({
                "sessions": [],
                "messages:f-one": [{"role": "user", "content": "from store"}]
            });
            write_file(
                &source.join("terax-ai-sessions.json"),
                &serde_json::to_vec(&store).unwrap(),
            );
            let future_bytes = br#"{"version":3,"messages":[{"role":"user","content":"future"}]}"#;
            write_file(
                &source.join("conversations/session-f-one.json"),
                future_bytes,
            );

            let manifest = export_legacy(&source, &output).unwrap();

            assert_eq!(
                fs::read(output.join("future/conversations/session-f-one.json")).unwrap(),
                future_bytes.to_vec()
            );
            let session: Value =
                serde_json::from_slice(&fs::read(output.join("sessions/f-one.json")).unwrap())
                    .unwrap();
            assert_eq!(session, json!([{"role": "user", "content": "from store"}]));
            assert!(manifest["warnings"]
                .as_array()
                .unwrap()
                .iter()
                .any(|warning| warning.as_str().unwrap().contains("future conversation")));
        }

        #[test]
        fn cli_requires_exactly_two_paths() {
            assert!(run_cli(&[]).is_err());
            assert!(run_cli(&[OsString::from("one")]).is_err());
            assert!(run_cli(&[
                OsString::from("one"),
                OsString::from("two"),
                OsString::from("three")
            ])
            .is_err());
        }
    }
}
