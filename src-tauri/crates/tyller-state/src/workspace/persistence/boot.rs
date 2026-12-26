//! Opens the saved workspace at startup, with its backup.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use super::super::{
    Space, SpaceMeta, TabKind, Workspace, WorkspaceEnv, WorkspaceError, DEFAULT_SPACE_ID,
};
use super::load::load_workspace;
use super::save::visit_leaves;
use super::{invalid, PersistenceError, WORKSPACE_STORE_NAME};

pub fn restored_cwds(workspace: &Workspace) -> Vec<(WorkspaceEnv, String)> {
    let mut result = Vec::new();
    for space in &workspace.spaces {
        // A remotely-preserved space must never be authorized as its local
        // placeholder env.
        if workspace.is_remote_preserved_space(&space.meta.id, &space.meta.env) {
            continue;
        }
        for tab in &space.tabs {
            if let TabKind::Terminal(terminal) = &tab.kind {
                visit_leaves(&terminal.tree, &mut |_, cwd| {
                    if let Some(cwd) = cwd.filter(|cwd| !cwd.is_empty()) {
                        if !result
                            .iter()
                            .any(|(env, path)| env == &space.meta.env && path == cwd)
                        {
                            result.push((space.meta.env.clone(), cwd.to_owned()));
                        }
                    }
                });
            }
        }
    }
    result
}

#[derive(Default)]
pub struct BootOptions {
    pub explicit_launch_dir: Option<String>,
    pub launch_dir: Option<String>,
    pub home: Option<String>,
    pub restored_home: Option<String>,
    pub default_env: WorkspaceEnv,
    pub now: f64,
}

pub(super) fn comparable_cwd(path: &str) -> std::borrow::Cow<'_, str> {
    use std::borrow::Cow;

    let drive_path =
        matches!(path.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic());
    let normalized = if drive_path || path.starts_with("\\\\") {
        Cow::Owned(path.replace('\\', "/"))
    } else {
        Cow::Borrowed(path)
    };
    let trimmed_len = normalized.trim_end_matches('/').len();
    let length = if trimmed_len == 0 {
        normalized.len()
    } else if drive_path && trimmed_len == 2 {
        3
    } else {
        trimmed_len
    };
    match normalized {
        Cow::Owned(mut path) => {
            path.truncate(length);
            Cow::Owned(path)
        }
        Cow::Borrowed(path) => Cow::Borrowed(&path[..length]),
    }
}

pub(super) fn fresh_tab_cwd(
    env: &WorkspaceEnv,
    restored_home: Option<String>,
    launch_dir: Option<String>,
    home: Option<String>,
) -> Option<String> {
    restored_home.or_else(|| match env {
        WorkspaceEnv::Local => launch_dir.or(home),
        WorkspaceEnv::Wsl { .. } | WorkspaceEnv::Ssh { .. } => None,
    })
}

pub fn boot_workspace(
    workspace: &mut Workspace,
    options: BootOptions,
) -> Result<(), WorkspaceError> {
    let BootOptions {
        explicit_launch_dir,
        launch_dir,
        home,
        restored_home,
        default_env,
        now,
    } = options;
    let explicit_launch_dir = explicit_launch_dir.filter(|path| !path.is_empty());
    let fresh_workspace = workspace.spaces.is_empty();
    if fresh_workspace {
        let id = DEFAULT_SPACE_ID.to_owned();
        let meta = SpaceMeta {
            id: id.clone(),
            orchestration: None,
            name: "Default".to_owned(),
            root: explicit_launch_dir
                .clone()
                .or_else(|| launch_dir.clone())
                .or_else(|| home.clone()),
            env: if explicit_launch_dir.is_some() {
                WorkspaceEnv::Local
            } else {
                default_env
            },
            color: None,
            view: None,
            host_window_label: None,
            return_to: None,
            created_at: now,
            updated_at: now,
        };
        workspace.active_id = Some(id.clone());
        workspace.space_mru.push(id);
        workspace.spaces.push(Space {
            meta,
            tabs: Vec::new(),
            active_tab_id: None,
            tab_mru: Vec::new(),
            persisted_active_tab_id: None,
            tab_groups: Vec::new(),
            page_tab: None,
        });
    }
    if let Some(cwd) = &explicit_launch_dir {
        let active_is_local = workspace.spaces.iter().any(|space| {
            Some(&space.meta.id) == workspace.active_id.as_ref()
                && space.meta.env == WorkspaceEnv::Local
                && !workspace.is_remote_preserved_space(&space.meta.id, &space.meta.env)
        });
        if !active_is_local {
            if let Some(id) = workspace
                .spaces
                .iter()
                .find(|space| {
                    space.meta.env == WorkspaceEnv::Local
                        && !workspace.is_remote_preserved_space(&space.meta.id, &space.meta.env)
                })
                .map(|space| space.meta.id.clone())
            {
                workspace.select_space(&id)?;
            } else {
                workspace.create_space(
                    "Local".into(),
                    Some(cwd.clone()),
                    WorkspaceEnv::Local,
                    now,
                )?;
            }
        }
    }
    let Some(index) = workspace
        .spaces
        .iter()
        .position(|space| Some(&space.meta.id) == workspace.active_id.as_ref())
    else {
        return Ok(());
    };
    let space = &workspace.spaces[index];
    let explicit = explicit_launch_dir.is_some();
    let selected = if let Some(cwd) = explicit_launch_dir {
        let target = comparable_cwd(&cwd);
        let matching_tab = space.tabs.iter().find(|tab| match &tab.kind {
            TabKind::Terminal(terminal) => terminal
                .tree
                .leaf_cwd(terminal.active_leaf_id)
                .is_some_and(|saved| comparable_cwd(saved) == target),
            _ => false,
        });
        if let Some(tab) = matching_tab {
            Some(tab.id)
        } else {
            let tab = workspace.fresh_terminal(Some(cwd), false, false, true, None)?;
            let id = tab.id;
            workspace.spaces[index].tabs.push(tab);
            Some(id)
        }
    } else if space.tabs.is_empty() {
        let cwd = if fresh_workspace && space.meta.env == WorkspaceEnv::Local {
            launch_dir
        } else {
            fresh_tab_cwd(&space.meta.env, restored_home, launch_dir, home)
        };
        let tab = workspace.fresh_terminal(cwd, false, false, true, None)?;
        let id = tab.id;
        workspace.spaces[index].tabs.push(tab);
        Some(id)
    } else {
        space.active_tab_id
    };
    if let Some(id) = selected {
        workspace.spaces[index].select_tab(id);
        if explicit {
            workspace.spaces[index].persisted_active_tab_id = Some(id);
        }
    }
    workspace.sync_groups();
    Ok(())
}

/// Exclusive, verified backup of the pre-migration bytes. Returns the
/// backup path. Fails if `path` exists with different contents: a backup
/// is created once and never overwritten by a later conversion.
pub fn ensure_backup(path: &Path, original: &[u8]) -> Result<PathBuf, PersistenceError> {
    let backup = backup_path(path);
    match std::fs::read(&backup) {
        Ok(existing) if existing == original => Ok(backup),
        Ok(_) => Err(invalid(
            "a different pre-migration backup already exists; refusing to overwrite it",
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            let parent = backup
                .parent()
                .ok_or_else(|| invalid("backup has no parent directory"))?;
            std::fs::create_dir_all(parent)?;
            // Create-new + write + sync, so a crash mid-backup never
            // leaves a truncated file that later reads as "the" backup.
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&backup)
                .map_err(|e| match e.kind() {
                    ErrorKind::AlreadyExists => invalid(
                        "a different pre-migration backup already exists; refusing to overwrite it",
                    ),
                    _ => PersistenceError::Io(e),
                })?;
            use std::io::Write;
            file.write_all(original)?;
            file.sync_all()?;
            drop(file);
            #[cfg(target_os = "linux")]
            {
                std::fs::File::open(parent)?.sync_all()?;
            }
            if std::fs::read(&backup)? != original {
                return Err(invalid("backup verification failed"));
            }
            Ok(backup)
        }
        Err(e) => Err(PersistenceError::Io(e)),
    }
}

pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_owned())
        .unwrap_or_else(|| WORKSPACE_STORE_NAME.into());
    name.push(".pre-solid2.bak");
    path.with_file_name(name)
}

/// Atomically restore `path` from a validated copy (`bytes` must parse as
/// a workspace document). The caller must have stopped the writer first.
pub fn rollback(path: &Path, bytes: &[u8]) -> Result<(), PersistenceError> {
    load_workspace(bytes)?;
    let parent = path
        .parent()
        .ok_or_else(|| invalid("store has no parent directory"))?;
    std::fs::create_dir_all(parent)?;
    let tmp = path.with_extension("json.pre-solid2-restore.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    #[cfg(target_os = "linux")]
    {
        std::fs::File::open(parent)?.sync_all()?;
    }
    Ok(())
}
