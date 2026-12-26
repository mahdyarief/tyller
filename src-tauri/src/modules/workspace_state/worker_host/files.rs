//! The files agents attach, kept inside the workspace folder.

use super::*;

/// Resolve `artifact` under the trusted `root`; an absolute path is given back
/// relative to it. Rejects `..` and everything that leads outside, also through
/// a symlink, and requires a regular file.
pub(super) fn confine_to_root(root: &str, artifact: &str) -> Result<(String, String), String> {
    let base = dunce::canonicalize(root).map_err(|_| "not_found")?;
    let given = Path::new(artifact);
    let allowed = |part| match part {
        Component::Normal(_) => true,
        Component::Prefix(_) | Component::RootDir => given.is_absolute(),
        Component::CurDir | Component::ParentDir => false,
    };
    if !given.components().all(allowed) {
        return Err("permission_denied".into());
    }
    let target = dunce::canonicalize(base.join(given)).map_err(|_| "not_found")?;
    let inside = target.strip_prefix(&base).ok().filter(|_| target.is_file());
    let inside = inside.ok_or("permission_denied")?;
    let relative = if given.is_absolute() {
        let parts: Option<Vec<_>> = inside.iter().map(|part| part.to_str()).collect();
        parts.ok_or("not_found")?.join("/")
    } else {
        artifact.to_owned()
    };
    let base = base.to_str().ok_or("not_found")?.to_owned();
    Ok((base, relative))
}

/// What an agent hears when the file it attached is refused. One answer for a
/// missing file and for one outside, so it does not tell which files exist.
pub(super) fn file_refused(error: String) -> String {
    match error.as_str() {
        "not_found" | "permission_denied" => "not_found:The file must exist in the workspace \
            folder. Save it there and send this again, or leave artifact out and put the path in \
            the message."
            .into(),
        _ => error,
    }
}

/// A reported result authorizes opening only when its recorded root still
/// canonicalizes to the worker's current root and the path matches exactly.
pub(super) fn artifact_authorized<'a>(
    mut results: impl Iterator<Item = &'a mailbox::ResultRef>,
    base: &str,
    artifact: &str,
) -> bool {
    results.any(|r| {
        dunce::canonicalize(&r.root).is_ok_and(|sent| sent.to_str() == Some(base))
            && r.path.as_deref() == Some(artifact)
    })
}

pub(super) fn resolve_in_root(root: &str, artifact: &str) -> Result<String, String> {
    let (base, relative) = confine_to_root(root, artifact)?;
    Path::new(&base)
        .join(relative)
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| "not_found".into())
}

/// The largest file a report may refer to; the editor reads no larger one.
pub(super) const MAX_RESULT_BYTES: u64 = 10 * 1024 * 1024;

pub(super) fn result_file(root: &str, artifact: &str) -> Result<mailbox::ResultRef, String> {
    let target = resolve_in_root(root, artifact)?;
    if std::fs::metadata(target).map_err(|_| "not_found")?.len() > MAX_RESULT_BYTES {
        return Err("too_large".into());
    }
    let (root, path) = confine_to_root(root, artifact)?;
    Ok(mailbox::ResultRef {
        root,
        path: Some(path),
    })
}

impl Workers {
    /// The full path of a file that this run reported or was sent, inside the
    /// Space's current folder. The finished list is kept per folder.
    pub(super) fn reported_file(
        &self,
        space: &str,
        root: &str,
        run_id: &str,
        artifact: &str,
    ) -> Result<String, String> {
        let root = if let Some(live) = self.live.get(run_id) {
            placement::file_root(live, root)?
        } else if let Some(previous) = self
            .tasks
            .finished(space)
            .iter()
            .find(|t| t.task_id == run_id)
            .and_then(|t| t.checkout.as_ref())
        {
            previous.checked_root(root)?
        } else {
            root
        };
        let base = dunce::canonicalize(root).map_err(|_| "not_found")?;
        let base = base.to_str().ok_or("not_found")?;
        let authorized = if let Some(run) = self.live.get(run_id) {
            run.inbox.list(run_id).is_ok_and(|messages| {
                let sent = messages.iter().filter_map(|m| m.result.as_ref());
                artifact_authorized(sent.chain(run.artifact.as_ref()), base, artifact)
            })
        } else {
            self.tasks
                .finished(space)
                .iter()
                .find(|task| task.task_id == run_id)
                .ok_or("stale_context")?
                .artifact
                .as_deref()
                == Some(artifact)
        };
        if !authorized {
            return Err("permission denied".into());
        }
        resolve_in_root(base, artifact)
    }
}
