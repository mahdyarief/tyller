use super::*;

struct FileWrite {
    file: &'static str,
    path: PathBuf,
    old: Option<Vec<u8>>,
    new: Vec<u8>,
}

/// `changes` is a list of `{agent, revision, set: {name: entry}, remove: [name]}`.
/// Every file is prepared and checked before the first one is written.
pub(super) fn save_with_backup(
    root: &Path,
    backup: &Path,
    changes: &Value,
) -> Result<Value, String> {
    check_root(root)?;
    let changes = changes.as_array().ok_or("changes must be a list")?;
    let mut writes: Vec<FileWrite> = Vec::new();
    let mut seen = Vec::new();
    for change in changes {
        let agent = Agent::ALL
            .into_iter()
            .find(|agent| change["agent"].as_str() == Some(agent.id()))
            .ok_or("unknown agent")?;
        if seen.contains(&agent) {
            return Err(format!("{} is listed twice", agent.id()));
        }
        seen.push(agent);
        writes.extend(prepare(root, agent, change)?);
    }
    let mut written = Vec::new();
    for write in &writes {
        write_file(root, backup, write).map_err(|error| {
            if written.is_empty() {
                error
            } else {
                format!("{error}. Already saved: {}", written.join(", "))
            }
        })?;
        written.push(write.file);
    }
    read(root)
}

fn prepare(root: &Path, agent: Agent, change: &Value) -> Result<Option<FileWrite>, String> {
    let file = agent.file(root);
    let path = config_path(root, file)?;
    let old = read_bytes(&path, file)?;
    let current = revision_of(old.as_deref().unwrap_or(&[]));
    if change["revision"].as_str() != Some(&current) {
        return Err(format!("stale revision: {file} changed on disk"));
    }
    let mut doc = agent.parse(file, old.as_deref())?;
    let stored = agent.stored(&doc)?;
    let existing = page_servers(agent, &stored)?;
    let empty = json!({});
    let set = validate_servers(change.get("set").unwrap_or(&empty), "servers")?;
    let place = |name| [agent.servers_at(), &[name]].concat();
    for name in change["remove"].as_array().into_iter().flatten() {
        let name = name.as_str().ok_or("server names must be strings")?;
        if set.contains_key(name) {
            return Err(format!("{name} is both set and removed"));
        }
        if stored.contains_key(name) {
            doc.remove(&place(name))?;
        }
    }
    for (name, entry) in set {
        if !stored.contains_key(name) {
            check_new(agent, name, entry)?;
        }
        ensure_address_not_swapped(name, entry, &existing)?;
        let entry = merge_object(existing.get(name).and_then(Value::as_object), entry, name)?;
        let next = agent.to_file(&entry, stored.get(name));
        // What the page leaves out of a plain entry is no change.
        if stored
            .get(name)
            .is_some_and(|old| agent.to_page(old) == entry)
        {
            continue;
        }
        apply(&mut doc, &mut place(name), stored.get(name), &next)
            .map_err(|e| format!("{file}: {e}"))?;
    }
    let new = doc.text().into_bytes();
    if new.len() > MAX_BYTES {
        return Err(format!("{file} would exceed the {MAX_BYTES} byte limit"));
    }
    if new == doc_bytes(agent, old.as_deref()) {
        return Ok(None);
    }
    agent.parse(file, Some(&new))?;
    Ok(Some(FileWrite {
        file,
        path,
        old,
        new,
    }))
}

/// What an untouched file, or a missing one, would be written as.
fn doc_bytes(agent: Agent, old: Option<&[u8]>) -> Vec<u8> {
    match old {
        Some(old) => old.to_vec(),
        None if agent == Agent::Codex => Vec::new(),
        None => b"{}\n".to_vec(),
    }
}

fn check_new(agent: Agent, name: &str, entry: &Value) -> Result<(), String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    if name.len() > 64 || !name.chars().all(plain) {
        return Err(format!(
            "{name}: use letters, digits, - and _ in a name, at most 64"
        ));
    }
    if agent == Agent::Freebuff && entry.get("url").is_some_and(|url| !url.is_null()) {
        return Err("Freebuff takes only tools that start with a command".into());
    }
    Ok(())
}

/// Writes only what differs, so comments beside the rest stay.
fn apply<'a>(
    doc: &mut Doc,
    path: &mut Vec<&'a str>,
    old: Option<&'a Value>,
    new: &'a Value,
) -> Result<(), String> {
    let (Some(Value::Object(old)), Value::Object(new)) = (old, new) else {
        return if old == Some(new) {
            Ok(())
        } else {
            doc.set(path, new)
        };
    };
    for key in old.keys().filter(|key| !new.contains_key(*key)) {
        path.push(key);
        doc.remove(path)?;
        path.pop();
    }
    for (key, value) in new {
        path.push(key);
        apply(doc, path, old.get(key), value)?;
        path.pop();
    }
    Ok(())
}

fn write_file(root: &Path, backup: &Path, write: &FileWrite) -> Result<(), String> {
    if let Some(old) = write.old.as_deref() {
        std::fs::create_dir_all(backup).map_err(|e| format!("prepare private backup: {e}"))?;
        write_backup(backup, write.file, old)?;
    }
    if let Some(dir) = write.path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    }
    // Again right before writing: neither the file nor its folder was swapped.
    if read_bytes(&config_path(root, write.file)?, write.file)? != write.old {
        return Err(format!("stale revision: {} changed on disk", write.file));
    }
    write_atomic(&write.path, &write.new)
}
