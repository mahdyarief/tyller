use super::*;
use merge::{Edit, Reference};
use std::collections::BTreeMap;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Change {
    v: u8,
    agent: String,
    revision: String,
    #[serde(default)]
    set: BTreeMap<String, Edit>,
    #[serde(default)]
    remove: Vec<String>,
    #[serde(default)]
    allow_shared: bool,
}

fn agent_by_id(id: &str) -> Result<Agent, String> {
    Agent::ALL
        .into_iter()
        .find(|a| a.id() == id)
        .ok_or_else(|| "Unknown agent".into())
}

fn source(root: &Path, reference: &Reference, name: &str) -> Result<Value, String> {
    if reference.name != name {
        return Err("Invalid source name".into());
    }
    let agent = agent_by_id(&reference.agent)?;
    let (revision, servers) = read_file(root, agent, agent.file(root))?;
    if reference.revision != revision {
        return Err("stale revision: source changed on disk".into());
    }
    servers
        .get(name)
        .cloned()
        .ok_or_else(|| "Missing source tool".into())
}

struct FileWrite {
    file: &'static str,
    path: PathBuf,
    old: Option<Vec<u8>>,
    new: Vec<u8>,
}

#[cfg(test)]
pub(super) fn save_with_backup(
    root: &Path,
    backup: &Path,
    changes: &Value,
) -> Result<Value, String> {
    save_authorized(root, backup, changes, &|| Ok(()))
}

pub(super) fn save_authorized(
    root: &Path,
    backup: &Path,
    changes: &Value,
    authorize: &impl Fn() -> Result<(), String>,
) -> Result<Value, String> {
    check_root(root)?;
    let changes: Vec<Change> =
        serde_json::from_value(changes.clone()).map_err(|_| "Invalid MCP changes")?;
    if changes.is_empty() {
        return Err("No MCP changes".into());
    }
    let mut writes = Vec::new();
    let mut seen = Vec::new();
    for change in &changes {
        let agent = agent_by_id(&change.agent)?;
        if change.v != 2
            || seen.contains(&agent)
            || change.set.is_empty() && change.remove.is_empty()
        {
            return Err("Invalid MCP changes".into());
        }
        seen.push(agent);
        writes.extend(prepare(root, agent, change)?);
    }
    for write in &writes {
        authorize()?;
        write_file(root, backup, write)?;
    }
    read(root)
}

fn prepare(root: &Path, agent: Agent, change: &Change) -> Result<Option<FileWrite>, String> {
    let file = agent.file(root);
    let path = config_path(root, file)?;
    let old = read_bytes(&path, file)?;
    let current = projection::revision(root, file, old.as_deref())?;
    if change.revision != current {
        return Err(format!("stale revision: {file} changed on disk"));
    }
    let mut doc = agent.parse(file, old.as_deref())?;
    let stored = agent.stored(&doc)?;
    let existing = page_servers(agent, &stored)?;
    let place = |name| [agent.servers_at(), &[name]].concat();
    let mut removed = std::collections::HashSet::new();
    for name in &change.remove {
        if !merge::valid_name(name)
            || !removed.insert(name)
            || change.set.contains_key(name)
            || !stored.contains_key(name)
        {
            return Err("Invalid removal".into());
        }
        doc.remove(&place(name)).map_err(|_| "Cannot remove tool")?;
    }
    for (name, edit) in &change.set {
        if !merge::valid_name(name) {
            return Err("Invalid tool name".into());
        }
        let previous = existing.get(name);
        let copied = edit
            .source
            .as_ref()
            .map(|reference| source(root, reference, name))
            .transpose()?;
        if previous.is_some() && copied.is_some() {
            return Err("Target already has this tool".into());
        }
        let entry = edit.apply(previous.or(copied.as_ref()))?;
        if previous == Some(&entry) {
            continue;
        }
        if previous.is_none() && agent == Agent::Freebuff && entry.get("url").is_some() {
            return Err("Freebuff takes only tools that start with a command".into());
        }
        let next = agent.to_file(&entry, stored.get(name));
        apply(&mut doc, &mut place(name), stored.get(name), &next)
            .map_err(|_| format!("{file} cannot be edited"))?;
    }
    #[cfg(unix)]
    if !change.allow_shared
        && old.is_some()
        && file_io::shared(&path)?
        && doc.text().as_bytes() != old.as_deref().unwrap_or_default()
    {
        return Err(format!(
            "{file} is shared. Confirm that other users can read its contents before saving."
        ));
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
        write_backup(backup, write.file, old)?;
    }
    // Again right before writing: neither the file nor its folder was swapped.
    if read_bytes(&config_path(root, write.file)?, write.file)? != write.old {
        return Err(format!("stale revision: {} changed on disk", write.file));
    }
    write_atomic(&write.path, &write.new)
}
