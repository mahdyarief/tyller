use super::*;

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

pub(super) struct ConvFile {
    pub(super) rel: String,
    pub(super) bytes: Vec<u8>,
    pub(super) format: &'static str,
    pub(super) messages: Value,
}

#[derive(Default)]
pub(super) struct FileStates {
    pub(super) valid: BTreeMap<String, ConvFile>,
    pub(super) non_valid: BTreeMap<String, String>,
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

pub(super) fn process_conversations(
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
    for entry in fs::read_dir(&dir).map_err(|error| format!("read {}: {error}", dir.display()))? {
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
                let bytes =
                    fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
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
                let bytes =
                    fs::read(&path).map_err(|error| format!("read {}: {error}", path.display()))?;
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
