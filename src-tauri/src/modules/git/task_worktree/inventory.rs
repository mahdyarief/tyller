use super::*;
use crate::modules::git::plumbing::common_dir;
use crate::modules::pty::PtyState;
use crate::modules::workspace_state::worker_host::Workers;
use std::sync::Mutex;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum InventoryReason {
    ExactMatch,
    MissingFolder,
    InterruptedCreation,
    MismatchedBranch,
    UnverifiedCheckout,
    UnknownProcess,
    Unclaimed,
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AssignmentRow {
    pub task: Option<TaskRecord>,
    pub checkout: Option<worktree::WorktreeEntry>,
    pub reason: InventoryReason,
    pub live_pty: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orphan_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<DiskUsage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cache_stores: Vec<String>,
}

// Unlike worktree::list, this must not grant access. Preserve literal paths
// (including newlines) without allowing a filename to synthesize a record.
pub(super) fn entries(repo: &ResolvedGitDirectory) -> Result<Vec<worktree::WorktreeEntry>> {
    let out = run_ok(
        repo,
        os_args(["worktree", "list", "--porcelain", "-z"]),
        "worktree inventory",
    )?;
    let text = std::str::from_utf8(&out.stdout)
        .map_err(|_| GitError::command("inventory", "invalid worktree encoding"))?;
    let mut rows = Vec::new();
    for block in text.split("\0\0").filter(|s| !s.is_empty()) {
        let mut fields = block.split('\0');
        let path = fields
            .next()
            .and_then(|s| s.strip_prefix("worktree "))
            .ok_or_else(|| GitError::command("inventory", "missing worktree path"))?;
        let mut lines = String::from("worktree placeholder\n");
        for field in fields {
            lines.push_str(&field.replace(['\n', '\r'], " "));
            lines.push('\n');
        }
        let mut entry = worktree::parse_worktree_list(&lines).remove(0);
        entry.is_main = rows.is_empty();
        entry.exists = Path::new(path).is_dir();
        entry.path = path.into();
        rows.push(entry);
    }
    Ok(rows)
}

pub(super) fn backlink(path: &Path, common: &Path) -> std::io::Result<bool> {
    use std::io::{Error, ErrorKind};
    use tyller_workspace_core::workspace::ReadRequest;

    let backend = crate::modules::workspace::backend_for(&WorkspaceEnv::Local);
    let read = |file: &Path| -> std::io::Result<String> {
        let request = ReadRequest {
            offset: 0,
            limit: 16 * 1024,
        };
        let result = backend.read(&to_canon(file), request)?;
        if result.bytes.len() > 16 * 1024 {
            return Err(ErrorKind::InvalidData.into());
        }
        String::from_utf8(result.bytes).map_err(|e| Error::new(ErrorKind::InvalidData, e))
    };
    let dot = path.join(".git");
    if !dot.symlink_metadata()?.is_file() {
        return Ok(false);
    }
    let contents = read(&dot)?;
    let Some(dir) = contents.trim_end().strip_prefix("gitdir: ") else {
        return Ok(false);
    };
    let admin = path.join(dir).canonicalize()?;
    if admin.parent() != Some(common.join("worktrees").as_path()) {
        return Ok(false);
    }
    let reverse = read(&admin.join("gitdir"))?;
    Ok(
        admin.join(reverse.trim_end()).canonicalize()? == dot.canonicalize()?
            && admin
                .join(read(&admin.join("commondir"))?.trim_end())
                .canonicalize()?
                == common,
    )
}

pub(super) fn classify(
    task: &TaskRecord,
    a: &WorktreeAssignment,
    common: &Path,
    entry: Option<&worktree::WorktreeEntry>,
) -> InventoryReason {
    use InventoryReason::*;
    if a.version != 1 || a.common_dir != to_canon(common) {
        return UnverifiedCheckout;
    }
    if a.stage == AssignmentStage::Reserved || task.status == TaskStatus::Creating {
        return InterruptedCreation;
    }
    let path = Path::new(&task.path);
    if matches!(path.try_exists(), Ok(false)) {
        return MissingFolder;
    }
    let Some(e) = entry else {
        return UnverifiedCheckout;
    };
    if e.branch.as_ref() != Some(&task.branch) || e.detached {
        return MismatchedBranch;
    }
    if !a.created_by_tyller
        || task.status != TaskStatus::Active
        || e.is_main
        || e.bare
        || e.prunable
        || e.head.is_none()
        || !path.canonicalize().is_ok_and(|p| to_canon(&p) == task.path)
        || !backlink(path, common).unwrap_or(false)
    {
        return UnverifiedCheckout;
    }
    ExactMatch
}

pub fn reconcile(
    registry: &WorkspaceRegistry,
    root: &str,
    home: &Path,
    live: impl Fn(&WorktreeAssignment, &str) -> Option<u32>,
) -> Result<Vec<AssignmentRow>> {
    let repo = open(registry, root, &WorkspaceEnv::Local)?;
    let common = common_dir(&repo)?;
    let canonical = to_canon(&repo.local_path);
    let tasks = Store::open(home)?
        .tasks()
        .iter()
        .filter(|t| {
            t.root == canonical && t.assignment.is_some() && t.status != TaskStatus::Archived
        })
        .cloned()
        .collect::<Vec<_>>();
    let mut git: BTreeMap<PathBuf, _> = entries(&repo)?
        .into_iter()
        .filter(|e| !e.is_main)
        .map(|e| (PathBuf::from(&e.path), e))
        .collect();
    let mut rows = Vec::new();
    for task in tasks {
        let Some(a) = &task.assignment else { continue };
        let checkout = git.remove(Path::new(&task.path));
        let mut reason = classify(&task, a, &common, checkout.as_ref());
        let live_pty = live(a, &task.path);
        if reason == InventoryReason::ExactMatch {
            reason = match (a.stage, live_pty) {
                (AssignmentStage::Bound, Some(_)) => InventoryReason::ExactMatch,
                (AssignmentStage::Ready | AssignmentStage::Failed, None) => {
                    InventoryReason::InterruptedCreation
                }
                _ => InventoryReason::UnknownProcess,
            };
        }
        rows.push(AssignmentRow {
            task: Some(task),
            checkout,
            reason,
            live_pty,
            orphan_path: None,
            size: None,
            cache_stores: Vec::new(),
        });
    }
    rows.extend(git.into_values().map(|entry| AssignmentRow {
        task: None,
        checkout: Some(entry),
        reason: InventoryReason::Unclaimed,
        live_pty: None,
        orphan_path: None,
        size: None,
        cache_stores: Vec::new(),
    }));
    // A crash can also leave a directory with neither a registration nor
    // a record. Enumerate only the host-owned project directory, never grant
    // access and never infer ownership from a filename.
    let project = home.join(assignment::project_dir(&repo, &to_canon(&common)));
    // Windows canonicalization adds a verbatim prefix to an ordinary home
    // path. Remove only that prefix, still rejecting redirected directories.
    if project
        .canonicalize()
        .is_ok_and(|actual| dunce::simplified(&actual) == dunce::simplified(&project))
    {
        if let Ok(dirs) = project.read_dir() {
            let known: std::collections::HashSet<String> = rows
                .iter()
                .filter_map(|r| {
                    r.task
                        .as_ref()
                        .map(|t| t.path.clone())
                        .or_else(|| r.checkout.as_ref().map(|e| e.path.clone()))
                })
                .collect();
            for dir in dirs.take(1024).flatten() {
                let path = to_canon(dir.path());
                if dir.file_type().is_ok_and(|kind| kind.is_dir()) && !known.contains(&path) {
                    rows.push(AssignmentRow {
                        task: None,
                        checkout: None,
                        reason: InventoryReason::Unclaimed,
                        live_pty: None,
                        orphan_path: Some(path),
                        size: None,
                        cache_stores: Vec::new(),
                    });
                }
            }
        }
    }
    if !registry.is_authorized(&repo.local_path) {
        return Err(GitError::PathOutsideWorkspace(repo.local_path));
    }
    Ok(rows)
}

#[tauri::command]
#[specta::specta]
pub async fn task_worktree_inventory(
    repo_root: String,
    app: AppHandle,
) -> std::result::Result<Vec<AssignmentRow>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let registry = app.state::<WorkspaceRegistry>();
        let home = dirs::home_dir().ok_or("missing home directory")?;
        let workers = app.state::<Mutex<Workers>>();
        let ptys = app.state::<PtyState>();
        let mut rows = reconcile(&registry, &repo_root, &home, |a, path| {
            workers.lock().ok()?.assignment_pty(&ptys, a, path)
        })
        .map_err(String::from)?;
        measure_rows(&registry, &mut rows);
        crate::modules::workspace_state::worker_host::cleanup::schedule(&app);
        Ok::<_, String>(rows)
    })
    .await
    .map_err(|e| e.to_string())?
}

pub(super) fn measure_rows(registry: &WorkspaceRegistry, rows: &mut [AssignmentRow]) {
    let started = Instant::now();
    for row in rows {
        let Some(entry) = &row.checkout else { continue };
        let path = Path::new(&entry.path);
        if !entry.exists
            || !registry.is_authorized(path)
            || !path.symlink_metadata().is_ok_and(|m| m.is_dir())
            || !path.canonicalize().is_ok_and(|p| to_canon(p) == entry.path)
        {
            continue;
        }
        let budget = Duration::from_millis(750).saturating_sub(started.elapsed());
        row.size = Some(measure(
            path,
            100_000,
            budget.min(Duration::from_millis(250)),
        ));
        row.cache_stores = storage::cache_stores(path);
    }
}
