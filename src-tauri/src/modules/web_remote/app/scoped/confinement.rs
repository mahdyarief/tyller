//! Keeping a path inside the folder of its space.

use super::*;

/// Confines `path` under a remote (non-local) root using the workspace
/// backend instead of the local file system. Absolute paths only, `..`
/// rejected, and the canonical result must stay inside `root_canonical`.
/// Missing paths are checked through their nearest existing ancestor.
pub fn confine_workspace(
    workspace: &dyn WorkspaceTrait,
    root_canonical: &Path,
    path: &str,
) -> Result<String, AccessError> {
    let p = Path::new(path);
    if !p.is_absolute() {
        return Err(AccessError::invalid_request("path must be absolute"));
    }
    if p.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }

    // Canonicalize the path; when it does not exist yet, walk up to the
    // nearest existing ancestor and re-attach the missing tail.
    let canonical = match workspace.canonicalize(path) {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let mut cur = PathBuf::from(path);
            let mut tail: Vec<std::ffi::OsString> = Vec::new();
            let mut resolved_ancestor: Option<String> = None;
            while !cur.as_os_str().is_empty() {
                match workspace.canonicalize(cur.to_string_lossy().as_ref()) {
                    Ok(c) => {
                        resolved_ancestor = Some(c);
                        break;
                    }
                    Err(e2) if e2.kind() == std::io::ErrorKind::NotFound => {
                        // There, but resolving to nothing: a dangling link, whose target may be outside.
                        if workspace
                            .symlink_metadata(cur.to_string_lossy().as_ref())
                            .is_ok()
                        {
                            return Err(AccessError::invalid_request("path escapes explorer root"));
                        }
                        if let Some(name) = cur.file_name() {
                            tail.push(name.to_os_string());
                        }
                        if !cur.pop() {
                            break;
                        }
                    }
                    Err(_) => {
                        return Err(AccessError::invalid_request("path escapes explorer root"))
                    }
                }
            }
            let Some(anc) = resolved_ancestor else {
                return Err(AccessError::invalid_request("path escapes explorer root"));
            };
            let mut res = PathBuf::from(anc);
            for comp in tail.iter().rev() {
                res.push(comp);
            }
            res.to_string_lossy().into_owned()
        }
        Err(_) => return Err(AccessError::invalid_request("path escapes explorer root")),
    };
    if !Path::new(&canonical).starts_with(root_canonical) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }
    Ok(path.to_string())
}

/// Resolve the workspace a remote Explorer call should use for a space.
/// `None` or null means "inherit the space env"; an explicit value must
/// match the space env (including SSH host).
pub fn space_workspace(
    workspace: Option<WorkspaceEnv>,
    space_env: &WorkspaceEnv,
) -> Result<WorkspaceEnv, AccessError> {
    match workspace {
        None => Ok(space_env.clone()),
        Some(ws) if ws == *space_env => Ok(ws),
        Some(_) => Err(AccessError::denied("workspace does not match space")),
    }
}

/// Confines `path` under `root`: absolute paths only, `..` components
/// rejected, and canonical (symlink-resolved) result must stay inside the
/// canonical root. Returns the display path to hand to native explorer.
pub fn confine(
    root_display: &str,
    root_canonical: &Path,
    path: &str,
) -> Result<String, AccessError> {
    // On Windows a verbatim path hides `..` behind forward slashes.
    let clean = to_canon(path);
    let p = Path::new(&clean);
    if !p.is_absolute() {
        return Err(AccessError::invalid_request("path must be absolute"));
    }
    if p.components().any(|c| c == std::path::Component::ParentDir) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }

    // Display-level confinement (covers not-yet-existing descendants), before
    // anything on disk is asked about the path.
    let root_norm = to_canon(root_display);
    let root_norm = root_norm.trim_end_matches('/');
    if clean != root_norm && !clean.starts_with(&format!("{root_norm}/")) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }
    // Resolve the path component by component, following every symlink we
    // meet (including dangling ones) and capping the number of hops. The
    // final component may not exist yet (new file). Compare the resolved
    // path against the canonical root.
    #[derive(Clone)]
    enum Step {
        Root,
        Cur,
        Parent,
        Normal(String),
    }
    let mut result = PathBuf::new();
    let mut queue: Vec<Step> = p
        .components()
        .map(|c| match c {
            std::path::Component::RootDir => Step::Root,
            std::path::Component::CurDir => Step::Cur,
            std::path::Component::ParentDir => Step::Parent,
            std::path::Component::Normal(n) => Step::Normal(n.to_string_lossy().into_owned()),
            std::path::Component::Prefix(_) => {
                Step::Normal(c.as_os_str().to_string_lossy().into_owned())
            }
        })
        .collect();
    let mut idx = 0usize;
    let mut hops = 0usize;
    while idx < queue.len() {
        let step = queue[idx].clone();
        idx += 1;
        match step {
            Step::Root => {
                // Keeps the drive on Windows.
                result.push("/");
            }
            Step::Cur => {}
            Step::Parent => {
                result.pop();
            }
            Step::Normal(name) => {
                result.push(&name);
                // A drive alone (`C:`) names the current folder, not an entry.
                if result.has_root() && result.is_symlink() {
                    hops += 1;
                    if hops > 64 {
                        return Err(AccessError::invalid_request("path escapes explorer root"));
                    }
                    let link = std::fs::read_link(&result)
                        .map_err(|_| AccessError::invalid_request("path escapes explorer root"))?;
                    result.pop();
                    let base = result.clone();
                    let target = if link.is_absolute() {
                        link
                    } else {
                        base.join(link)
                    };
                    let new_steps: Vec<Step> = target
                        .components()
                        .map(|c| match c {
                            std::path::Component::RootDir => Step::Root,
                            std::path::Component::CurDir => Step::Cur,
                            std::path::Component::ParentDir => Step::Parent,
                            std::path::Component::Normal(n) => {
                                Step::Normal(n.to_string_lossy().into_owned())
                            }
                            std::path::Component::Prefix(_) => {
                                Step::Normal(c.as_os_str().to_string_lossy().into_owned())
                            }
                        })
                        .collect();
                    for (i, st) in new_steps.into_iter().enumerate() {
                        queue.insert(idx + i, st);
                    }
                }
            }
        }
    }
    // The root is verbatim there, and case and short names do not matter.
    #[cfg(windows)]
    let result = crate::modules::workspace::canonical_or_resolved(&result);
    if !result.starts_with(root_canonical) {
        return Err(AccessError::invalid_request("path escapes explorer root"));
    }
    Ok(path.to_string())
}
