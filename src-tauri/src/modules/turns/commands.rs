use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use super::super::git::commands::mutation;
use super::super::git::open_worktree;
use super::super::git::review_page::{self, FilePatch, FileRequest, Page, PageProblem, PageScope};
use super::super::git::turn_marks::{self, LeftOut};
use super::super::git::turn_restore::{self, RestorePreview, RestoreTo, UndoOutcome, UndoRequest};
use super::super::git::utils::display_path;
use super::super::workspace::{WorkspaceEnv, WorkspaceRegistry};
use super::{folder_of, FolderTurns, Here, Turns};

/// How long an answer waits for a turn that just ended to be written down.
const SETTLE: Duration = Duration::from_secs(3);

/// The same path on a server is another folder.
fn only_local(workspace: Option<WorkspaceEnv>) -> Result<(), String> {
    if WorkspaceEnv::from_option(workspace).is_local() {
        return Ok(());
    }
    Err("turns are only supported in local workspaces".into())
}

async fn blocking<T: Send + 'static>(
    app: AppHandle,
    workspace: Option<WorkspaceEnv>,
    work: impl FnOnce(&AppHandle, &WorkspaceRegistry) -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    only_local(workspace)?;
    tauri::async_runtime::spawn_blocking(move || work(&app, &app.state::<WorkspaceRegistry>()))
        .await
        .map_err(|error| error.to_string())?
}

fn agents_in(app: &AppHandle, registry: &WorkspaceRegistry, root: &str) -> Result<Here, String> {
    let repo = open_worktree(registry, root, &WorkspaceEnv::Local).map_err(String::from)?;
    let turns = app.state::<Turns>();
    turns.settle(SETTLE);
    Ok(
        turns.here(registry, &display_path(&repo.local_path), |place| {
            folder_of(app, place)
        }),
    )
}

#[derive(Debug, Serialize, specta::Type)]
pub struct ReviewPage {
    page: Page,
    turns: FolderTurns,
}

/// Freezes the folder and lists what changed, with the turns kept there.
#[tauri::command]
#[specta::specta]
pub async fn review_page(
    root: String,
    scope: PageScope,
    workspace: Option<WorkspaceEnv>,
    app: AppHandle,
) -> Result<ReviewPage, PageProblem> {
    let workspace = WorkspaceEnv::from_option(workspace);
    tauri::async_runtime::spawn_blocking(move || {
        let turns = app.state::<Turns>();
        turns.settle(SETTLE);
        let (page, book) = review_page::page(&app.state(), &root, &scope, &workspace)?;
        let turns = turns.view(&page.root, &book);
        Ok(ReviewPage { page, turns })
    })
    .await
    .unwrap_or_else(|error| {
        Err(PageProblem::Failed {
            message: error.to_string(),
        })
    })
}

/// Keeps turns in this repository from now on, or stops and deletes all of them.
#[tauri::command]
#[specta::specta]
pub async fn review_follow(
    root: String,
    on: bool,
    workspace: Option<WorkspaceEnv>,
    app: AppHandle,
) -> Result<(), String> {
    blocking(app, workspace, move |app, registry| {
        let repo = open_worktree(registry, &root, &WorkspaceEnv::Local).map_err(String::from)?;
        let turns = app.state::<Turns>();
        let root = display_path(&repo.local_path);
        if on {
            turn_marks::follow(&repo).map_err(String::from)?;
            turns.switched(&root);
            return Ok(());
        }
        turn_marks::unfollow(&repo).map_err(String::from)?;
        // A snapshot under way would otherwise be stored after the clean-up.
        turns.settle(Duration::from_secs(30));
        turns.switched(&root);
        turn_marks::forget(&repo).map_err(Into::into)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn review_files(
    root: String,
    from: String,
    to: String,
    files: Vec<FileRequest>,
    spacing: bool,
    workspace: Option<WorkspaceEnv>,
    app: AppHandle,
) -> Result<Vec<FilePatch>, String> {
    blocking(app, workspace, move |_, registry| {
        review_page::files(registry, &root, &from, &to, &files, spacing).map_err(Into::into)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn review_mark_reviewed(
    root: String,
    tree: String,
    left_out: Vec<LeftOut>,
    workspace: Option<WorkspaceEnv>,
    app: AppHandle,
) -> Result<(), String> {
    blocking(app, workspace, move |_, registry| {
        review_page::mark_reviewed(registry, &root, &tree, left_out).map_err(Into::into)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn review_undo(
    root: String,
    request: UndoRequest,
    workspace: Option<WorkspaceEnv>,
    app: AppHandle,
) -> Result<UndoOutcome, String> {
    only_local(workspace)?;
    mutation(app, root, None, None, move |registry, root, _| {
        turn_restore::undo(registry, root, &request).map_err(Into::into)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn review_restore_preview(
    root: String,
    to: RestoreTo,
    workspace: Option<WorkspaceEnv>,
    app: AppHandle,
) -> Result<RestorePreview, String> {
    blocking(app, workspace, move |app, registry| {
        let here = agents_in(app, registry, &root)?;
        turn_restore::preview(registry, &root, to, here.working, here.unseen).map_err(Into::into)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn review_restore(
    root: String,
    to: RestoreTo,
    expected: Option<String>,
    workspace: Option<WorkspaceEnv>,
    app: AppHandle,
) -> Result<UndoOutcome, String> {
    only_local(workspace)?;
    let handle = app.clone();
    mutation(app, root, None, None, move |registry, root, _| {
        let working = agents_in(&handle, registry, root)?.working;
        turn_restore::restore(registry, root, to, expected.as_deref(), working).map_err(Into::into)
    })
    .await
}
