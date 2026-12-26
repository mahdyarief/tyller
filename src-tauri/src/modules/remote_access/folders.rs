//! The explorer of a page: listing and changing folders of its spaces.

use super::*;

impl SolidAccess {
    fn explorer_prefs(
        args: &serde_json::Value,
    ) -> Result<tyller_state::explorer::Preferences, AccessError> {
        let raw = args
            .get("preferences")
            .ok_or_else(|| AccessError::invalid_request("missing preferences"))?;
        serde_json::from_value(raw.clone())
            .map_err(|_| AccessError::invalid_request("invalid preferences"))
    }

    pub(super) async fn explorer_open(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let token = args
            .get("token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing token"))?;
        let space_id = args
            .get("spaceId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
        let root = args
            .get("root")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing root"))?;
        if !scope.space_ids.contains(space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let meta = self
            .workspace_service()
            .remote_space_meta(space_id)?
            .ok_or_else(|| AccessError::not_found("No such space."))?;
        // `null`/absent workspace inherits the space env. An explicit
        // workspace must match the space env (including SSH host).
        let workspace_arg = args.get("workspace");
        let is_null_or_absent =
            workspace_arg.is_none() || workspace_arg == Some(&serde_json::Value::Null);
        let workspace: Option<WorkspaceEnv> = if is_null_or_absent {
            None
        } else {
            Some(
                serde_json::from_value(workspace_arg.unwrap().clone())
                    .map_err(|_| AccessError::invalid_request("invalid workspace"))?,
            )
        };
        let effective_env = scoped::space_workspace(workspace, &meta.env)?;
        let anchor = meta.root.clone().unwrap_or_else(|| root.to_string());
        let (canonical_root, confined) = if meta.env.is_local() {
            let registry = self
                .app
                .state::<super::super::workspace::WorkspaceRegistry>();
            let canonical_root = trusted_root(&registry, &anchor)?;
            let confined = scoped::confine(&anchor, &canonical_root, root)?;
            (canonical_root, confined)
        } else {
            let env = meta.env.clone();
            let anchor2 = anchor.clone();
            let root2 = root.to_string();
            tauri::async_runtime::spawn_blocking(move || {
                let ws = super::super::workspace::backend_for(&env);
                let canon = ws
                    .canonicalize(&anchor2)
                    .map_err(|_| AccessError::invalid_request("explorer root unavailable"))?;
                let canonical_root = std::path::PathBuf::from(canon);
                let confined = scoped::confine_workspace(ws.as_ref(), &canonical_root, &root2)?;
                Ok::<_, AccessError>((canonical_root, confined))
            })
            .await
            .map_err(|_| AccessError::workspace_unavailable("explorer task failed"))??
        };
        let prefs = Self::explorer_prefs(args)?;
        let label = self.relay_label_of(scope)?;
        {
            let docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get(token) else {
                return Err(scoped::stream_expired("scoped document expired"));
            };
            if !doc.matches_scope(scope) {
                return Err(scoped::stream_expired("scoped document expired"));
            }
        }
        let webview = scoped::relay_webview(&self.app, &label)?;
        // Idempotent: reopening the same space+root returns the existing id,
        // so a remount that races its own unsubscribe reuses the root record.
        let root_id = explorer::explorer_open(
            self.app.clone(),
            webview,
            space_id.to_string(),
            confined,
            Some(effective_env),
            prefs,
            token.to_string(),
        )
        .await
        .map_err(|e| AccessError::invalid_request(&e))?;
        let (evicted, label_to_release) = {
            let mut docs = self.documents.lock().unwrap();
            let Some(doc) = docs.get_mut(token) else {
                return Err(scoped::stream_expired("scoped document expired"));
            };
            if !doc.explorer_roots.contains_key(&root_id) {
                doc.explorer_order.push_back(root_id.clone());
            }
            doc.explorer_roots.insert(
                root_id.clone(),
                scoped::ExplorerRootRec {
                    space_id: space_id.to_string(),
                    canonical: canonical_root,
                    display: root.to_string(),
                },
            );
            let mut order = std::mem::take(&mut doc.explorer_order);
            let evicted = scoped::evict_explorer_roots(doc, &mut order);
            doc.explorer_order = order;
            doc.bump();
            (evicted, label.clone())
        };
        if !evicted.is_empty() {
            let app = &self.app as &dyn TopicDemand;
            for id in &evicted {
                let _ = app.set_demand(&label_to_release, &format!("explorer:{id}:meta"), false);
            }
        }
        self.touch();
        Ok(serde_json::Value::String(root_id))
    }

    pub(super) async fn explorer_action(
        &self,
        scope: &AccessScope,
        cmd: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let root_id = args
            .get("rootId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing rootId"))?;
        let tokens = self.scoped_doc_tokens(scope)?;
        let (rec, label, owner_token) = {
            let docs = self.documents.lock().unwrap();
            let found = tokens.iter().find_map(|t| {
                docs.get(t).and_then(|d| {
                    d.explorer_roots
                        .get(root_id)
                        .cloned()
                        .map(|r| (t.clone(), r))
                })
            });
            let Some((owner_token, rec)) = found else {
                return Err(AccessError::not_found("explorer root not owned"));
            };
            let label = self.relay_label_of(scope)?;
            (rec, label, owner_token)
        };
        if !self.doc_matches(&owner_token, scope) {
            return Err(scoped::stream_expired("scoped document expired"));
        }
        if !scope.space_ids.contains(&rec.space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let meta = self
            .workspace_service()
            .remote_space_meta(&rec.space_id)?
            .ok_or_else(|| AccessError::not_found("No such space."))?;
        let anchor = meta.root.clone().unwrap_or_else(|| rec.display.clone());
        let canonical_root = if meta.env.is_local() {
            std::fs::canonicalize(&anchor)
                .map_err(|_| AccessError::invalid_request("explorer root unavailable"))?
        } else {
            let canon = super::super::workspace::backend_for(&meta.env)
                .canonicalize(&anchor)
                .map_err(|_| AccessError::invalid_request("explorer root unavailable"))?;
            std::path::PathBuf::from(canon)
        };
        if canonical_root != rec.canonical {
            return Err(AccessError::invalid_request("explorer root changed"));
        }
        let webview = scoped::relay_webview(&self.app, &label)?;
        let result = match cmd {
            "explorer_set_expanded" => {
                let path = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing path"))?;
                let confined = if meta.env.is_local() {
                    scoped::confine(&rec.display, &rec.canonical, path)?
                } else {
                    let ws = super::super::workspace::backend_for(&meta.env);
                    let canonical = rec.canonical.clone();
                    let path = path.to_string();
                    tauri::async_runtime::spawn_blocking(move || {
                        scoped::confine_workspace(ws.as_ref(), &canonical, &path)
                    })
                    .await
                    .map_err(|_| AccessError::workspace_unavailable("explorer task failed"))??
                };
                let expanded = args
                    .get("expanded")
                    .and_then(|v| v.as_bool())
                    .ok_or_else(|| AccessError::invalid_request("missing expanded"))?;
                explorer::explorer_set_expanded(
                    self.app.clone(),
                    webview,
                    root_id.to_string(),
                    confined,
                    expanded,
                )
                .await
            }
            "explorer_refresh" => {
                let path = args
                    .get("path")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| AccessError::invalid_request("missing path"))?;
                let confined = if meta.env.is_local() {
                    scoped::confine(&rec.display, &rec.canonical, path)?
                } else {
                    let ws = super::super::workspace::backend_for(&meta.env);
                    let canonical = rec.canonical.clone();
                    let path = path.to_string();
                    tauri::async_runtime::spawn_blocking(move || {
                        scoped::confine_workspace(ws.as_ref(), &canonical, &path)
                    })
                    .await
                    .map_err(|_| AccessError::workspace_unavailable("explorer task failed"))??
                };
                explorer::explorer_refresh(self.app.clone(), webview, root_id.to_string(), confined)
                    .await
            }
            "explorer_set_preferences" => {
                let prefs = Self::explorer_prefs(args)?;
                explorer::explorer_set_preferences(
                    self.app.clone(),
                    webview,
                    root_id.to_string(),
                    prefs,
                )
                .await
            }
            _ => return Err(AccessError::invalid_request("unknown explorer command")),
        };
        result.map_err(|e| AccessError::invalid_request(&e))?;
        {
            let mut docs = self.documents.lock().unwrap();
            if let Some(doc) = docs.get_mut(&owner_token) {
                doc.needs_snapshot = true;
                doc.bump();
            }
        }
        self.touch();
        Ok(serde_json::Value::Null)
    }

    /// `{spaceId, path?}`; lists the directories below a granted root.
    pub(super) fn fs_list_dirs_scoped(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let obj = args
            .as_object()
            .ok_or_else(|| AccessError::invalid_request("unexpected argument"))?;
        if obj.keys().any(|k| k != "spaceId" && k != "path") {
            return Err(AccessError::invalid_request("unexpected argument"));
        }
        let space_id = obj
            .get("spaceId")
            .and_then(|v| v.as_str())
            .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
        let path = match obj.get("path") {
            Some(serde_json::Value::String(s)) => Some(s.as_str()),
            Some(serde_json::Value::Null) | None => None,
            _ => return Err(AccessError::invalid_request("invalid path")),
        };
        let can_create = self
            .app
            .try_state::<WebRemoteState>()
            .map(|state| state.devices().has_app(&scope.device_id))
            .unwrap_or(false);

        // Local space without a folder: start from home (create-space
        // devices only; monitor-only devices keep the old error).
        let root_meta = self.workspace_service().remote_space_meta(space_id)?;
        let local_no_folder = root_meta
            .as_ref()
            .is_some_and(|m| m.env.is_local() && m.root.is_none());
        if local_no_folder {
            if !can_create {
                return Err(AccessError::not_found("space has no folder"));
            }
            let home = dirs::home_dir()
                .ok_or_else(|| AccessError::not_found("home folder unavailable"))?;
            let home = crate::modules::fs::to_canon(&home);
            let target = match path {
                None => home,
                Some(p) => {
                    if !std::path::Path::new(p).is_absolute() {
                        return Err(AccessError::invalid_request("path must be absolute"));
                    }
                    p.to_string()
                }
            };
            return list_scoped_dirs("/", std::path::Path::new("/"), Some(&target));
        }

        let (display, canonical) = self.granted_local_root(scope, space_id)?;
        // Devices that may create a space can navigate up to /, even from the
        // space root. Monitor-only devices stay inside their granted space.
        if can_create {
            let target = match path {
                None => display.clone(),
                Some(p) => {
                    // Inside the granted space: accept (and keep canonical
                    // confinement for the initial/root case). Outside: absolute only.
                    if scoped::confine(&display, &canonical, p).is_err()
                        && !std::path::Path::new(p).is_absolute()
                    {
                        return Err(AccessError::invalid_request("path must be absolute"));
                    }
                    p.to_string()
                }
            };
            return list_scoped_dirs("/", std::path::Path::new("/"), Some(&target));
        }

        let inside = match path {
            None => true,
            Some(p) => scoped::confine(&display, &canonical, p).is_ok(),
        };
        if !inside {
            return Err(AccessError::denied("path is outside this space"));
        }
        list_scoped_dirs(&display, &canonical, path)
    }
}

/// Lists the immediate subdirectories of `root` (or of a confined `path`):
/// dotdirs and symlinks leaving the granted root are skipped, names are
/// sorted case-insensitively and `parent` is `null` at the root.
pub(super) fn list_scoped_dirs(
    display: &str,
    canonical: &std::path::Path,
    path: Option<&str>,
) -> Result<serde_json::Value, AccessError> {
    let display_root = display.trim_end_matches('/');
    let display_root = if display_root.is_empty() {
        "/"
    } else {
        display_root
    };
    let dir_display = path.unwrap_or(display_root).trim_end_matches('/');
    let dir_display = if dir_display.is_empty() {
        display_root
    } else {
        dir_display
    };
    if dir_display != display_root {
        scoped::confine(display_root, canonical, dir_display)?;
    }
    let real = std::fs::canonicalize(dir_display)
        .map_err(|_| AccessError::not_found("folder not found"))?;
    if !real.starts_with(canonical) {
        return Err(AccessError::invalid_request("path escapes space root"));
    }
    let meta = std::fs::metadata(&real).map_err(|_| AccessError::not_found("folder not found"))?;
    if !meta.is_dir() {
        return Err(AccessError::invalid_request("not a folder"));
    }
    let entries =
        std::fs::read_dir(&real).map_err(|_| AccessError::not_found("folder not found"))?;
    let mut dirs: Vec<(String, String)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let entry_path = entry.path();
        let Ok(link_meta) = std::fs::symlink_metadata(&entry_path) else {
            continue;
        };
        let is_dir = if link_meta.is_symlink() {
            // Symlinks are followed only when they stay inside the grant.
            match std::fs::canonicalize(&entry_path) {
                Ok(target) => {
                    target.starts_with(canonical)
                        && std::fs::metadata(&target).is_ok_and(|m| m.is_dir())
                }
                Err(_) => false,
            }
        } else {
            link_meta.is_dir()
        };
        if !is_dir {
            continue;
        }
        let child_display = if dir_display == display_root {
            if display_root == "/" {
                format!("/{name}")
            } else {
                format!("{display_root}/{name}")
            }
        } else {
            format!("{dir_display}/{name}")
        };
        dirs.push((name, child_display));
    }
    dirs.sort_by(|a, b| tyller_state::explorer::natural_cmp(&a.0, &b.0));
    let parent = (dir_display != display_root).then(|| {
        std::path::Path::new(dir_display)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
            .filter(|p| {
                if display_root == "/" {
                    true
                } else {
                    p.starts_with(&format!("{display_root}/"))
                }
            })
            .unwrap_or_else(|| display_root.to_string())
    });
    Ok(serde_json::json!({
        "path": dir_display,
        "parent": parent,
        "dirs": dirs.into_iter()
            .map(|(name, path)| serde_json::json!({ "name": name, "path": path }))
            .collect::<Vec<_>>(),
    }))
}
