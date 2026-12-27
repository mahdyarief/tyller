use super::{usage::local_root, worker_host::Caller, workspace_app, WorkspaceService};
use crate::modules::{
    fs,
    web_remote::{devices::OrchestrationGrant, WebRemoteState},
};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, Webview};

mod claude;
mod context;
mod contract;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod launch;
pub use contract::*;

pub struct Context {
    pub workspace: PathBuf,
    pub space: SpaceKey,
    pub activation: u64,
    pub caller: Caller,
}

fn permitted(grant: &OrchestrationGrant, action: &ChatAction) -> bool {
    grant.view
        && match action {
            ChatAction::Archive {} => false,
            ChatAction::Policy { .. } => grant.manage && grant.approve && grant.assign,
            ChatAction::Snapshot {} | ChatAction::Page { .. } => true,
            ChatAction::ConfigureWake { enabled, .. } => grant.manage && (!enabled || grant.assign),
            ChatAction::AssignWake { .. } | ChatAction::SendMessage { .. } => grant.assign,
            ChatAction::Stop { .. } => grant.stop,
            ChatAction::ConfirmEngine { .. } | ChatAction::SelectEngine { .. } => grant.manage,
        }
}

fn validate(request: &ChatRequest) -> Result<(), String> {
    let valid_id = |id: &str| !id.trim().is_empty() && id.len() <= 128;
    let valid = match &request.action {
        ChatAction::SendMessage { request, text, .. } => {
            valid_id(request)
                && !request.starts_with("wake/")
                && !text.trim().is_empty()
                && text.len() <= INPUT_BYTES
        }
        ChatAction::Stop { turn, .. } => valid_id(turn),
        ChatAction::Page { before } => *before > 0,
        _ => true,
    };
    if !valid || request.space_id.trim().is_empty() {
        return Err("invalid_request".into());
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn coordinator_chat(
    webview: Webview,
    request: ChatRequest,
) -> Result<ChatReply, String> {
    dispatch(
        workspace_app(&webview)?,
        Caller::Desktop(webview.label().to_owned()),
        request,
    )
    .await
}

pub(crate) async fn dispatch(
    app: AppHandle,
    caller: Caller,
    request: ChatRequest,
) -> Result<ChatReply, String> {
    validate(&request)?;
    fs::blocking(move || {
        let context = app.state::<WorkspaceService>().with_session(|session| {
            let (meta, root) = local_root(&session.model, &request.space_id)?;
            let pref = meta.orchestration.unwrap_or_default();
            if !pref.enabled || request.activation_epoch != u64::from(pref.activation_epoch) {
                return Err("stale_context".into());
            }
            let allowed = match &caller {
                Caller::Desktop(label) => meta.window() == label,
                Caller::Browser(scope) => {
                    scope.space_ids.contains(&meta.id)
                        && app
                            .state::<WebRemoteState>()
                            .devices()
                            .orchestration_grant(&scope.device_id, scope.grant_epoch, &meta.id)
                            .is_some_and(|grant| permitted(&grant, &request.action))
                }
            };
            if !allowed {
                return Err("not granted".into());
            }
            Ok(Context {
                workspace: session.path.clone(),
                space: SpaceKey {
                    id: meta.id.clone(),
                    root,
                },
                activation: request.activation_epoch,
                caller,
            })
        })?;
        runner::execute(&app, context, request.action)
    })
    .await
}

pub mod codex;
pub mod engine;
pub(super) mod events;
pub mod grant;
pub mod journal;
pub(crate) mod lifecycle;
mod policy;
mod runner;
pub(super) use runner::remove;
pub(crate) use runner::wake::{permissions_changed, recheck, shutdown};
pub(super) use runner::wake::{report as wake_report, signal as wake_signal};

pub fn publish(app: &AppHandle, space: &SpaceKey, change: &ChatChanged) {
    wake_signal(&space.id);
    app.state::<super::StateStream>().publish(
        &format!("chat:{}", space.id),
        tyller_state::Change::Replace(serde_json::json!(change)),
    );
}

#[cfg(test)]
mod tests;
