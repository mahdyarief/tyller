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
    #[serde(default)]
    allow_global: bool,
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
    removal: bool,
    sources: Vec<Reference>,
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
    save_at_scope(
        root,
        backup,
        changes,
        authorize,
        dirs::home_dir().as_deref(),
    )
}

pub(super) fn save_at_scope(
    root: &Path,
    backup: &Path,
    changes: &Value,
    authorize: &impl Fn() -> Result<(), String>,
    home: Option<&Path>,
) -> Result<Value, String> {
    let physical = check_root(root)?;
    let backup = match backup.strip_prefix(root) {
        Ok(relative) => physical.join(relative),
        Err(_) => backup.to_owned(),
    };
    let backup = backup.as_path();
    let root = physical.as_path();
    let home = adapters::is_home(root, home);
    if changes.get("undo").is_some() {
        return restore(root, backup, changes, authorize, home);
    }
    let changes: Vec<Change> =
        serde_json::from_value(changes.clone()).map_err(|_| "Invalid MCP changes")?;
    if changes.is_empty() {
        return Err("No MCP changes".into());
    }
    let mut writes = Vec::new();
    let mut seen = Vec::new();
    let mut statuses = Vec::new();
    for change in &changes {
        let agent = agent_by_id(&change.agent)?;
        if change.v != 2
            || seen.contains(&agent)
            || change.set.is_empty() && change.remove.is_empty()
            || !change.set.is_empty() && !change.remove.is_empty()
        {
            return Err("Invalid MCP changes".into());
        }
        agent.require_confirmation(home, change.allow_global)?;
        seen.push(agent);
        let file = agent.file(root);
        let write = prepare(root, agent, change)?;
        let status = if write.is_some() {
            "pending"
        } else {
            "unchanged"
        };
        statuses.push(json!({"agent":agent.id(),"file":file,"status":status}));
        if let Some(write) = write {
            writes.push((statuses.len() - 1, write))
        }
    }
    writes.sort_by_key(|(_, write)| write.removal);
    let mut stages = Vec::new();
    for (index, write) in &writes {
        let staged = stage_write(backup, write);
        match staged {
            Ok(stage) => stages.push(stage),
            Err(error) => {
                statuses[*index]["status"] = json!("failed");
                statuses[*index]["error"] = json!(error);
                return Ok(result(root, home, statuses));
            }
        }
    }
    for ((index, write), stage) in writes.iter().zip(stages) {
        match authorize().and_then(|_| publish(root, write, stage, authorize)) {
            Ok(undo) => {
                statuses[*index]["status"] = json!("saved");
                if let Some(undo) = undo {
                    statuses[*index]["undo"] = undo;
                }
            }
            Err(error) => {
                statuses[*index]["status"] = json!("failed");
                statuses[*index]["error"] = json!(error);
                break;
            }
        }
    }
    Ok(result(root, home, statuses))
}

fn result(root: &Path, home: bool, statuses: Vec<Value>) -> Value {
    let mut page = read_with_home(root, home)
        .unwrap_or_else(|_| json!({"v":2,"files":[],"reloadFailed":true}));
    page["results"] = Value::Array(statuses);
    page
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
    let mut intended = doc.value()?;
    let mut expected = &mut intended;
    for key in agent.servers_at() {
        let value = expected.entry(*key).or_insert_with(|| json!({}));
        expected = value.as_object_mut().ok_or("Invalid server map")?;
    }
    let place = |name| [agent.servers_at(), &[name]].concat();
    let mut removed = std::collections::HashSet::new();
    let mut sources = Vec::new();
    for name in &change.remove {
        if !merge::valid_name(name)
            || !removed.insert(name)
            || change.set.contains_key(name)
            || !stored.contains_key(name)
        {
            return Err("Invalid removal".into());
        }
        expected.remove(name);
        doc.remove(&place(name)).map_err(|_| "Cannot remove tool")?;
    }
    for (name, edit) in &change.set {
        if !merge::valid_name(name) {
            return Err("Invalid tool name".into());
        }
        let previous = existing.get(name);
        let reference = edit.reference()?;
        let copied = reference
            .map(|reference| source(root, reference, name))
            .transpose()?;
        if let Some(reference) = reference {
            if reference.agent == agent.id() {
                return Err("Choose a different source agent.".into());
            }
            sources.push(reference.clone());
        }
        let entry = if let Some(mut candidate) = copied {
            if edit.replace_variant.is_some() {
                let destination = previous.ok_or("No existing tool to replace.")?;
                agent.replace_variant(candidate, destination)?
            } else {
                if previous.is_some() {
                    return Err("Target already has this tool".into());
                }
                agent.prepare_copy(&mut candidate)?;
                edit.apply(Some(&candidate))?
            }
        } else {
            edit.apply(previous)?
        };
        if previous == Some(&entry) {
            continue;
        }
        if agent == Agent::Freebuff
            && entry.get("params").is_some()
            && previous.is_some_and(|old| old["url"] != entry["url"])
        {
            return Err(
                "Edit the remote parameters in the Freebuff terminal before changing the endpoint."
                    .into(),
            );
        }
        let next = agent.encode(&entry, stored.get(name))?;
        expected.insert(name.clone(), next.clone());
        apply(&mut doc, &mut place(name), stored.get(name), &next)
            .map_err(|_| format!("{file} cannot be edited"))?;
    }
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
    let result = agent
        .parse(file, Some(&new))?
        .value()
        .map_err(|_| "Invalid result")?;
    if agent == Agent::Codex && expected.is_empty() && !result.contains_key("mcp_servers") {
        intended.remove("mcp_servers");
    }
    if intended != result {
        return Err(format!("{file} would lose configuration data"));
    }
    Ok(Some(FileWrite {
        file,
        path,
        old,
        new,
        removal: !change.remove.is_empty(),
        sources,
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

struct Staged {
    backup: Option<file_io::Stage>,
    replacement: file_io::Stage,
    undo: Option<Value>,
}

fn stage_write(backup: &Path, write: &FileWrite) -> Result<Staged, String> {
    let replacement = file_io::stage(&write.path, &write.new, false)?;
    let backup = write
        .old
        .as_ref()
        .map(|old| file_io::stage(&file_io::backup_file(backup, write.file), old, true))
        .transpose()?;
    let undo = if let Some(old) = &write.old {
        let backup = projection::revision(&write.path, write.file, Some(old))?;
        let published = projection::revision(&write.path, write.file, Some(&write.new))?;
        Some(json!({"backup":backup,"published":published}))
    } else {
        None
    };
    Ok(Staged {
        backup,
        replacement,
        undo,
    })
}

fn publish(
    root: &Path,
    write: &FileWrite,
    stage: Staged,
    authorize: &impl Fn() -> Result<(), String>,
) -> Result<Option<Value>, String> {
    let check = || {
        for reference in &write.sources {
            source(root, reference, &reference.name)?;
        }
        if read_bytes(&write.path, write.file)? != write.old {
            return Err("stale revision: file changed on disk".to_owned());
        }
        Ok(())
    };
    check()?;
    if let Some(backup) = stage.backup {
        backup.publish()?;
    }
    authorize()?;
    check()?;
    stage.replacement.publish()?;
    Ok(stage.undo)
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    v: u8,
    agent: String,
    undo: Undo,
    #[serde(default, rename = "allowGlobal")]
    allow_global: bool,
}
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Undo {
    backup: String,
    published: String,
}

fn restore(
    root: &Path,
    backup: &Path,
    changes: &Value,
    authorize: &impl Fn() -> Result<(), String>,
    home: bool,
) -> Result<Value, String> {
    let request: Restore = serde_json::from_value(changes.clone()).map_err(|_| "Invalid undo")?;
    if request.v != 2 {
        return Err("Invalid undo".into());
    }
    let agent = agent_by_id(&request.agent)?;
    agent.require_confirmation(home, request.allow_global)?;
    let file = agent.file(root);
    let path = config_path(root, file)?;
    let old = file_io::read_private(&file_io::backup_file(backup, file), file)?;
    let live = read_bytes(&path, file)?.ok_or("Missing file")?;
    if projection::revision(&path, file, Some(&old))? != request.undo.backup
        || projection::revision(&path, file, Some(&live))? != request.undo.published
    {
        return Err("stale revision: file or backup changed on disk".into());
    }
    agent.parse(file, Some(&old))?;
    let staged = file_io::stage(&path, &old, false)?;
    authorize()?;
    if read_bytes(&path, file)?.as_ref() != Some(&live) {
        return Err("stale revision: file changed on disk".into());
    }
    staged.publish()?;
    Ok(result(
        root,
        home,
        vec![json!({"agent":agent.id(),"file":file,"status":"saved"})],
    ))
}
