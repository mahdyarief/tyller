use tauri::State;

use super::blocking;
use super::supersede::Supersede;
use crate::modules::workspace::{backend_for, WorkspaceEnv};
use tyller_workspace_core::grep::{
    GlobRequest, GlobResponse, GrepPattern, GrepRequest, GrepResponse,
};

/// Supersession key for the command palette's live content search: each new
/// query cancels the previous walk on its worker threads.
const INTERACTIVE_KEY: &str = "grep-interactive";

#[tauri::command]
#[specta::specta]
pub async fn fs_grep(
    pattern: String,
    root: String,
    glob: Option<Vec<String>>,
    case_insensitive: Option<bool>,
    max_results: Option<usize>,
    workspace: Option<WorkspaceEnv>,
) -> Result<GrepResponse, String> {
    blocking(move || {
        run_grep(
            pattern,
            root,
            glob,
            case_insensitive,
            max_results,
            workspace,
        )
    })
    .await
}

pub fn run_grep(
    pattern: String,
    root: String,
    glob: Option<Vec<String>>,
    case_insensitive: Option<bool>,
    max_results: Option<usize>,
    workspace: Option<WorkspaceEnv>,
) -> Result<GrepResponse, String> {
    if pattern.is_empty() {
        return Err("empty pattern".into());
    }
    let workspace = WorkspaceEnv::from_option(workspace);
    backend_for(&workspace).grep(
        &GrepRequest {
            root,
            pattern: GrepPattern::Regex {
                pattern,
                case_insensitive: case_insensitive.unwrap_or(false),
            },
            globs: glob.unwrap_or_default(),
            max_results,
        },
        &|| false,
    )
}

/// Interactive content search for the command palette. Treats the query as a
/// literal (smart-case), and self-cancels when a newer query arrives. The
/// generation is bumped when the command is dispatched, so the previous walk
/// stops even though it is still occupying a blocking thread.
#[tauri::command]
#[specta::specta]
pub async fn fs_grep_interactive(
    supersede: State<'_, Supersede>,
    pattern: String,
    root: String,
    max_results: Option<usize>,
    workspace: Option<WorkspaceEnv>,
) -> Result<GrepResponse, String> {
    let ticket = supersede.begin(INTERACTIVE_KEY);
    blocking(move || {
        run_grep_interactive(pattern, root, max_results, workspace, &|| {
            ticket.is_superseded()
        })
    })
    .await
}

pub fn run_grep_interactive(
    pattern: String,
    root: String,
    max_results: Option<usize>,
    workspace: Option<WorkspaceEnv>,
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<GrepResponse, String> {
    if pattern.trim().is_empty() {
        return Err("empty pattern".into());
    }
    let workspace = WorkspaceEnv::from_option(workspace);
    backend_for(&workspace).grep(
        &GrepRequest {
            root,
            pattern: GrepPattern::Literal { text: pattern },
            globs: Vec::new(),
            max_results,
        },
        cancel,
    )
}

#[tauri::command]
#[specta::specta]
pub async fn fs_glob(
    pattern: String,
    root: String,
    max_results: Option<usize>,
    workspace: Option<WorkspaceEnv>,
) -> Result<GlobResponse, String> {
    blocking(move || run_glob(pattern, root, max_results, workspace)).await
}

pub fn run_glob(
    pattern: String,
    root: String,
    max_results: Option<usize>,
    workspace: Option<WorkspaceEnv>,
) -> Result<GlobResponse, String> {
    if pattern.is_empty() {
        return Err("empty pattern".into());
    }
    let workspace = WorkspaceEnv::from_option(workspace);
    backend_for(&workspace).glob(&GlobRequest {
        root,
        pattern,
        max_results,
    })
}

#[cfg(test)]
mod tests;
