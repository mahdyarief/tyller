use std::path::PathBuf;
use std::sync::OnceLock;

use tauri::{AppHandle, Manager, Webview};

use super::*;
use crate::modules::web_remote::{access::AccessScope, WebRemoteState};
use crate::modules::workspace::{WorkspaceEnv, WorkspaceRegistry};

static GITHUB: OnceLock<Github> = OnceLock::new();

/// Only local folders may establish a GitHub repository context.
pub(crate) fn only_local(workspace: Option<WorkspaceEnv>) -> Result<()> {
    match WorkspaceEnv::from_option(workspace) {
        WorkspaceEnv::Local => Ok(()),
        WorkspaceEnv::Wsl { .. } => Err(GithubProblem::Wsl),
        WorkspaceEnv::Ssh { .. } => Err(GithubProblem::failed(
            "GitHub is only supported in local workspaces",
        )),
    }
}

fn granted_roots(app: &AppHandle, label: &str, write: bool) -> Result<Option<Vec<PathBuf>>> {
    if !label.starts_with("remote-") {
        return Ok(None);
    }
    let state = app.state::<WebRemoteState>();
    let (client, _) = state
        .relay_sessions()
        .and_then(|sessions| sessions.client_for_label(label))
        .ok_or(GithubProblem::NotFound)?;
    let devices = state.devices();
    if !devices.has_app(&client.device_id)
        || (write && !devices.is_full(&client.device_id, client.grant_epoch))
    {
        return Err(GithubProblem::NotFound);
    }
    let space_ids = devices
        .granted_spaces(&client.device_id, client.grant_epoch)
        .ok_or(GithubProblem::NotFound)?;
    let scope = AccessScope {
        device_id: client.device_id,
        session_id: client.session_id,
        document_id: client.document_id,
        grant_epoch: client.grant_epoch,
        space_ids,
        tab: String::new(),
    };
    let access = state.access();
    if !access.current(&scope) {
        return Err(GithubProblem::NotFound);
    }
    Ok(Some(access.granted_space_roots(&scope)))
}

/// A pull request that a task links to, only of the repository of its folder.
/// It blocks, and the caller has checked who may ask.
pub(crate) fn read_pull(app: &AppHandle, folder: &str, link: &str) -> Result<(u32, GithubItem)> {
    let github = GITHUB.get_or_init(Github::default);
    let registry = app.state::<WorkspaceRegistry>();
    let repo = github.discover(&registry, folder, &WorkspaceEnv::Local, None)?;
    let number = pull_number(&repo, link).ok_or(GithubProblem::NotFound)?;
    Ok((number, github.item(&repo, number, None)?))
}

pub(super) fn pull_number(repo: &GithubRepo, link: &str) -> Option<u32> {
    let own = format!("https://{}/{}/{}/pull/", repo.host, repo.owner, repo.name);
    let number = match link.get(..own.len()) {
        Some(start) if start.eq_ignore_ascii_case(&own) => &link[own.len()..],
        _ => link.strip_prefix('#')?,
    };
    number.parse().ok()
}

#[test]
fn a_link_is_read_only_in_the_repository_of_its_folder() {
    let repo = GithubRepo {
        host: "github.com".into(),
        owner: "o".into(),
        name: "r".into(),
    };
    for (link, number) in [
        ("https://github.com/O/r/pull/12", Some(12)),
        ("#7", Some(7)),
        ("https://github.com/o/other/pull/12", None),
        ("https://github.com/o/r/pull/12/files", None),
        ("1234567", None),
    ] {
        assert_eq!(pull_number(&repo, link), number, "{link}");
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce(&Github) -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(move || work(GITHUB.get_or_init(Github::default)))
        .await
        .unwrap_or_else(|error| Err(GithubProblem::failed(error.to_string())))
}

async fn in_repo<T: Send + 'static>(
    webview: Webview,
    repo: GithubRepo,
    write: bool,
    read: impl FnOnce(&Github, &GithubRepo) -> Result<T> + Send + 'static,
) -> Result<T> {
    let app = webview.app_handle().clone();
    let label = webview.label().to_owned();
    blocking(move |github| {
        if let Some(roots) = granted_roots(&app, &label, write)? {
            github.admit_paired(&app.state::<WorkspaceRegistry>(), &repo, &roots)?;
        }
        read(github, &repo)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn github_repository(
    folder: String,
    workspace: Option<WorkspaceEnv>,
    webview: Webview,
) -> Result<GithubRepo> {
    let workspace = WorkspaceEnv::from_option(workspace);
    only_local(Some(workspace.clone()))?;
    let app = webview.app_handle().clone();
    let label = webview.label().to_owned();
    blocking(move |github| {
        let roots = granted_roots(&app, &label, false)?;
        github.discover(
            &app.state::<WorkspaceRegistry>(),
            &folder,
            &workspace,
            roots.as_deref(),
        )
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn github_item(repo: GithubRepo, number: u32, webview: Webview) -> Result<GithubItem> {
    let question = format!("item:{number}:{}", webview.label());
    in_repo(webview, repo, false, move |github, repo| {
        github.item(repo, number, Some(&github.ask(&question)))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn github_files(
    repo: GithubRepo,
    number: u32,
    base: String,
    head: String,
    webview: Webview,
) -> Result<GithubFiles> {
    let question = format!("files:{number}:{}", webview.label());
    in_repo(webview, repo, false, move |github, repo| {
        github.files(repo, number, &base, &head, Some(&github.ask(&question)))
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn github_mine(repo: GithubRepo, webview: Webview) -> Result<Vec<GithubFound>> {
    let asker = webview.label().to_owned();
    in_repo(webview, repo, false, move |github, repo| {
        github.mine(repo, &asker)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn github_search(
    repo: GithubRepo,
    words: String,
    webview: Webview,
) -> Result<Vec<GithubFound>> {
    let asker = webview.label().to_owned();
    in_repo(webview, repo, false, move |github, repo| {
        github.search(repo, &words, &asker)
    })
    .await
}

#[tauri::command]
#[specta::specta]
pub async fn github_merge(
    repo: GithubRepo,
    number: u32,
    method: MergeMethod,
    head: String,
    webview: Webview,
) -> Result<()> {
    in_repo(webview, repo, true, move |github, repo| {
        github.merge(repo, number, method, &head)
    })
    .await
}
