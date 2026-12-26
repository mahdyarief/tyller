//! Files and Git changes read inside the folder of a space.

use super::*;

impl SolidAccess {
    /// `{spaceId, path}`; confined under the granted local root.
    pub(super) fn fs_read_file_scoped(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let values = string_args(args, &["spaceId", "path"])?;
        let (display, canonical) = self.granted_local_root(scope, &values[0])?;
        read_scoped_path(&display, &canonical, &values[1])
    }

    /// `{token, spaceId}` only: the repository is the granted root, never a
    /// caller-supplied path.
    pub(super) fn scm_open_scoped(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let values = string_args(args, &["token", "spaceId"])?;
        let (token, space_id) = (values[0].as_str(), values[1].as_str());
        let (display, canonical) = self.granted_local_root(scope, space_id)?;
        let label = self.relay_label_of(scope)?;
        if !self.doc_matches(token, scope) {
            return Err(scoped::stream_expired("scoped document expired"));
        }
        // Use the repo pinned for this space when one exists (contract: pilih repo),
        // otherwise fall back to the space folder.
        let cwd = self
            .app
            .try_state::<crate::modules::scm::ScmState>()
            .and_then(|state| state.pinned_root_for(&label, space_id, "local"))
            .unwrap_or_else(|| display.clone());
        let topics = super::super::scm::open_for_remote(&self.app, &label, token, cwd)
            .map_err(|e| AccessError::invalid_request(&e))?;
        let Some(topics) = topics else {
            return Ok(serde_json::Value::Null);
        };
        let repo_root = match scm_root_within(&canonical, topics.repo_root()) {
            Ok(root) => root,
            Err(unavailable) => return Ok(unavailable),
        };
        let repo_id = topics.repo_id().to_string();
        {
            let mut docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get_mut(token) else {
                return Err(scoped::stream_expired("scoped document expired"));
            };
            if !doc.matches_scope(scope) {
                return Err(scoped::stream_expired("scoped document expired"));
            }
            doc.scm_repos.insert(
                repo_id.clone(),
                scoped::ScmRepoRec {
                    space_id: space_id.to_string(),
                    repo_root,
                },
            );
            doc.bump();
        }
        self.touch();
        Ok(serde_json::json!({
            "repoId": repo_id,
            "summaryTopic": topics.summary_topic(),
            "filesTopic": topics.files_topic(),
        }))
    }

    /// `{spaceId, repoId, path, staged}`; `path` is repo-relative.
    pub(super) async fn git_diff_scoped(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        // `staged` is optional but must be a bool when present.
        let (space_id, repo_id, path, staged) = git_diff_args(args)?;
        let (_display, granted) = self.granted_local_root(scope, &space_id)?;
        let repo_root = {
            let tokens = self.scoped_doc_tokens(scope)?;
            let docs = self.documents.lock().unwrap();
            tokens
                .iter()
                .filter_map(|t| docs.get(t))
                .find_map(|d| owned_repo_root(d, &repo_id, &space_id).ok())
                .ok_or_else(|| AccessError::not_found("repository not owned"))?
        };
        let joined = repo_relative_path(&repo_root, &granted, &path)?;
        let app = self.app.clone();
        let display_root = repo_root.to_string_lossy().into_owned();
        let display_path = joined.to_string_lossy().into_owned();
        let result = tauri::async_runtime::spawn_blocking(move || {
            let registry = app.state::<super::super::workspace::WorkspaceRegistry>();
            super::super::git::operations::diff_content(
                &registry,
                &display_root,
                &display_path,
                staged,
                None,
                &WorkspaceEnv::Local,
            )
        })
        .await
        .map_err(|_| AccessError::invalid_request("diff failed"))?
        .map_err(|e| AccessError::invalid_request(&e.to_string()))?;
        Ok(git_diff_payload(result))
    }
}

/// A repo owned by this document; `space_id` empty skips the space check.
pub(super) fn owned_repo_root(
    doc: &scoped::RemoteDocument,
    repo_id: &str,
    space_id: &str,
) -> Result<std::path::PathBuf, AccessError> {
    let Some(rec) = doc.scm_repos.get(repo_id) else {
        return Err(AccessError::not_found("repository not owned"));
    };
    if !space_id.is_empty() && rec.space_id != space_id {
        return Err(AccessError::not_found("repository not owned"));
    }
    Ok(rec.repo_root.clone())
}

/// Canonical repository root when it lies inside the granted space; a repo
/// above the space root would expose files outside the grant through `:files`.
pub(super) fn scm_root_within(
    granted: &std::path::Path,
    repo_root: &str,
) -> Result<std::path::PathBuf, serde_json::Value> {
    let canonical = std::fs::canonicalize(repo_root)
        .map_err(|_| serde_json::json!({ "unavailable": "repository root is unavailable" }))?;
    if canonical.starts_with(granted) {
        Ok(canonical)
    } else {
        Err(serde_json::json!({
            "unavailable": "repository root is outside this space",
        }))
    }
}

/// `{spaceId, repoId, path, staged}` with `staged` defaulting to false.
pub(super) fn git_diff_args(
    args: &serde_json::Value,
) -> Result<(String, String, String, bool), AccessError> {
    let obj = args
        .as_object()
        .ok_or_else(|| AccessError::invalid_request("unexpected argument"))?;
    if obj
        .keys()
        .any(|k| !matches!(k.as_str(), "spaceId" | "repoId" | "path" | "staged"))
    {
        return Err(AccessError::invalid_request("unexpected argument"));
    }
    let get = |key: &str| {
        obj.get(key)
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| AccessError::invalid_request(&format!("missing {key}")))
    };
    let staged = match obj.get("staged") {
        Some(serde_json::Value::Bool(b)) => *b,
        Some(serde_json::Value::Null) | None => false,
        _ => return Err(AccessError::invalid_request("invalid staged")),
    };
    Ok((get("spaceId")?, get("repoId")?, get("path")?, staged))
}

/// Joins a repo-relative `path` to `repo_root` and confines the result under
/// the granted canonical root: absolute paths, `..` and empty are rejected
/// before any I/O.
pub(super) fn repo_relative_path(
    repo_root: &std::path::Path,
    granted: &std::path::Path,
    path: &str,
) -> Result<std::path::PathBuf, AccessError> {
    let rel = std::path::Path::new(path);
    if path.is_empty()
        || rel.is_absolute()
        || rel
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(AccessError::invalid_request(
            "path must be repository-relative",
        ));
    }
    let joined = repo_root.join(rel);
    let real = match std::fs::canonicalize(&joined) {
        Ok(real) => real,
        // A deleted file (its diff still comes from index/HEAD): validate the
        // nearest existing ancestor and re-attach the missing tail.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            resolve_deleted_path(repo_root, &joined)?
        }
        Err(_) => return Err(AccessError::not_found("file not found")),
    };
    if !real.starts_with(repo_root) || !real.starts_with(granted) {
        return Err(AccessError::invalid_request("path escapes space root"));
    }
    Ok(real)
}

/// The spelling a deleted path resolves to: its deepest existing ancestor,
/// canonicalized, with the missing components re-attached.
pub(super) fn resolve_deleted_path(
    repo_root: &std::path::Path,
    joined: &std::path::Path,
) -> Result<std::path::PathBuf, AccessError> {
    let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
    let mut cursor = joined;
    loop {
        let Some(name) = cursor.file_name() else {
            return Err(AccessError::invalid_request(
                "path must be repository-relative",
            ));
        };
        let Some(parent) = cursor.parent() else {
            return Err(AccessError::invalid_request(
                "path must be repository-relative",
            ));
        };
        tail.push(name);
        match std::fs::canonicalize(parent) {
            Ok(canonical_parent) => {
                if !canonical_parent.starts_with(repo_root) {
                    return Err(AccessError::invalid_request("path escapes space root"));
                }
                let mut resolved = canonical_parent;
                for component in tail.iter().rev() {
                    resolved.push(component);
                }
                return Ok(resolved);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => cursor = parent,
            Err(_) => return Err(AccessError::not_found("file not found")),
        }
    }
}

/// `GitDiffContentResult` JSON, with contents blanked once both sides exceed
/// the scoped read cap.
fn git_diff_payload(result: super::super::git::types::GitDiffContentResult) -> serde_json::Value {
    let total = result.original_content.len() + result.modified_content.len();
    let too_large = total as u64 > MAX_SCOPED_READ;
    serde_json::json!({
        "originalContent": if too_large { String::new() } else { result.original_content },
        "modifiedContent": if too_large { String::new() } else { result.modified_content },
        "isBinary": result.is_binary,
        "fallbackPatch": result.fallback_patch,
        "truncated": result.truncated || too_large,
    })
}

pub(super) fn read_scoped_path(
    display: &str,
    canonical: &std::path::Path,
    path: &str,
) -> Result<serde_json::Value, AccessError> {
    scoped::confine(display, canonical, path)?;
    let real = std::fs::canonicalize(path).map_err(|_| AccessError::not_found("file not found"))?;
    if !real.starts_with(canonical) {
        return Err(AccessError::invalid_request("path escapes space root"));
    }
    let meta = std::fs::metadata(&real).map_err(|_| AccessError::not_found("file not found"))?;
    if !meta.is_file() {
        return Err(AccessError::invalid_request("not a file"));
    }
    let size = meta.len();
    if size > MAX_SCOPED_READ {
        return Ok(serde_json::json!({
            "kind": "tooLarge",
            "path": path,
            "size": size,
            "limit": MAX_SCOPED_READ,
        }));
    }
    // Read the resolved path, never the caller's string: the final
    // component may have been swapped to a symlink after `confine`.
    let mut bytes = Vec::with_capacity(size as usize);
    {
        use std::io::Read as _;
        let file =
            std::fs::File::open(&real).map_err(|_| AccessError::not_found("file not found"))?;
        file.take(MAX_SCOPED_READ + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| AccessError::invalid_request("file unreadable"))?;
    }
    let size = bytes.len() as u64;
    if size > MAX_SCOPED_READ {
        return Ok(serde_json::json!({
            "kind": "tooLarge",
            "path": path,
            "size": size,
            "limit": MAX_SCOPED_READ,
        }));
    }
    let head = &bytes[..bytes.len().min(8192)];
    let is_text = !head.contains(&0) && std::str::from_utf8(&bytes).is_ok();
    if !is_text {
        return Ok(serde_json::json!({
            "kind": "binary",
            "path": path,
            "size": size,
            "mime": scoped_mime(path),
        }));
    }
    let content = String::from_utf8(bytes).unwrap_or_default();
    let language = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    Ok(serde_json::json!({
        "kind": "text",
        "path": path,
        "size": size,
        "content": content,
        "language": language,
    }))
}

fn scoped_mime(path: &str) -> &'static str {
    match std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}
