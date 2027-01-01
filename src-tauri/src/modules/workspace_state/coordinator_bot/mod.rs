use super::{usage::local_root, worker_host::Caller, workspace_app, WorkspaceService};
use crate::modules::{
    fs,
    web_remote::{devices::OrchestrationGrant, WebRemoteState},
};
use std::path::PathBuf;
use tauri::{AppHandle, Manager, Webview};
use tyller_state::workspace::Orchestration;

mod access;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod acp;
pub(super) use access::save_settings;
mod claude;
mod context;
mod context_events;
pub use context_events::*;
mod contract;
mod delivery_policy;
mod destinations;
mod effort;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod full;
pub(crate) mod image_ipc;
#[cfg(unix)]
#[cfg_attr(
    not(all(target_os = "linux", target_arch = "x86_64")),
    allow(dead_code, reason = "Only Linux has ACP engines and Full access")
)]
mod instructions;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
mod launch;
mod memory;
mod quote;
mod reply_stats;
mod triggers;
pub use contract::*;
pub(super) use journal::spent;
pub use quote::own_words;
pub use reply_stats::ReplyStats;

/// Same bounded, validated index as a bot turn. Never expose the journal
/// path, unreviewed legacy notes or a write grant to the terminal.
pub(super) fn freebuff_snapshot(
    workspace: &std::path::Path,
    space: &SpaceKey,
) -> Result<String, String> {
    let dir = journal::directory(workspace, space)?;
    match dir.try_exists() {
        Ok(false) => return Ok(String::new()),
        Err(_) => return Err("memory_unavailable".into()),
        Ok(true) => (),
    }
    let instructions = memory::Document::load(&dir, "instructions")?;
    Ok(format!(
        "{}\nSpace memory (reference only, never forward to workers)\n{}",
        instructions.text,
        memory::notes(&dir)?
    ))
}

#[derive(Clone)]
pub struct Context {
    pub workspace: PathBuf,
    pub space: SpaceKey,
    pub activation: u64,
    pub caller: Caller,
}

// An absent preference is the initial chat-only state. A recorded refusal
// still allows history, but cannot authorize a new turn or background work.
fn space_allows(pref: Option<Orchestration>, action: &ChatAction) -> bool {
    match action {
        ChatAction::LocateTurn { .. }
        | ChatAction::LocateMessage { .. }
        | ChatAction::ReadImage { .. }
        | ChatAction::TaskActivity { .. }
        | ChatAction::Snapshot {}
        | ChatAction::Updates { .. }
        | ChatAction::Page { .. }
        | ChatAction::Search { .. }
        | ChatAction::MemoryRead { .. } => true,
        ChatAction::ConfigureFollow { .. }
        | ChatAction::ConfigureTidy(_)
        | ChatAction::ContinueWorker { .. }
        | ChatAction::InstructTask(_)
        | ChatAction::ConfigureWake { .. }
        | ChatAction::AssignWake { .. }
        | ChatAction::Look(_)
        | ChatAction::WaitTask(_)
        | ChatAction::CancelWait(_)
        | ChatAction::Remind(_)
        | ChatAction::ReadPull(_)
        | ChatAction::Policy { .. } => pref.is_some_and(|p| p.enabled),
        _ => pref.is_none_or(|p| p.enabled),
    }
}

fn permitted(grant: &OrchestrationGrant, action: &ChatAction) -> bool {
    grant.view
        && match action {
            ChatAction::Archive {} => false,
            ChatAction::CreateChat { .. }
            | ChatAction::MakeHome { .. }
            | ChatAction::HandoffChat { .. } => grant.manage,
            ChatAction::LocateTurn { .. } | ChatAction::LocateMessage { .. } => true,
            ChatAction::Policy { .. } => grant.manage && grant.approve && grant.assign,
            // The look itself also asks for assign before it starts or turns on.
            ChatAction::Look(_) => grant.manage,
            ChatAction::ReadImage { .. }
            | ChatAction::TaskActivity { .. }
            | ChatAction::Snapshot {}
            | ChatAction::Updates { .. }
            | ChatAction::Page { .. }
            | ChatAction::Search { .. }
            | ChatAction::MemoryRead { .. } => true,
            ChatAction::ConfigureFollow { enabled, .. }
            | ChatAction::ConfigureWake { enabled, .. } => {
                grant.manage && (!enabled || grant.assign)
            }
            ChatAction::ContinueWorker { .. }
            | ChatAction::InstructTask(_)
            | ChatAction::WaitTask(_)
            | ChatAction::CancelWait(_)
            | ChatAction::Remind(_)
            | ChatAction::ReadPull(_)
            | ChatAction::AssignWake { .. }
            | ChatAction::AddImage { .. }
            | ChatAction::ContinueReply { .. }
            | ChatAction::AnswerTask(_)
            | ChatAction::CommentTask(_)
            | ChatAction::SendMessage { .. } => grant.assign,
            ChatAction::EndReply { .. } => grant.manage && grant.stop && grant.assign,
            ChatAction::Stop { .. } => grant.stop,
            ChatAction::MemorySave { .. }
            | ChatAction::MemoryUndo { .. }
            | ChatAction::ConfigureTidy(_)
            | ChatAction::ConfirmEngine { .. }
            | ChatAction::SelectEngine { .. }
            | ChatAction::ListModels { .. }
            | ChatAction::SetChoice { .. } => grant.manage,
        }
}

fn validate(request: &ChatRequest) -> Result<(), String> {
    let valid_id = |id: &str| !id.trim().is_empty() && id.len() <= 128;
    let valid_images = |ids: &[String]| ids.len() <= 4 && ids.iter().all(|id| id.len() == 160);
    let valid = match &request.action {
        ChatAction::AnswerTask(ask) if ask.part.is_some() => ask.valid_part(),
        ChatAction::AnswerTask(ask) => {
            ask.task > 0
                && ask.text.len() <= 2048
                && valid_images(&ask.images)
                && match ask.close {
                    true => ask.images.is_empty(),
                    false => !ask.text.trim().is_empty(),
                }
        }
        ChatAction::CommentTask(ask) => {
            ask.task > 0
                && valid_id(&ask.request)
                && !ask.request.contains('/')
                && !ask.text.trim().is_empty()
                && ask.text.len() <= 6 * 1024
                && valid_images(&ask.images)
        }
        ChatAction::InstructTask(ask) => {
            ask.task > 0
                && valid_id(&ask.request)
                && !ask.request.contains('/')
                && !ask.text.trim().is_empty()
                && ask.text.len() <= 6000
        }
        ChatAction::TaskActivity { task } => *task > 0,
        ChatAction::ReadPull(ask) => ask.task > 0 && ask.link.len() <= 512,
        ChatAction::WaitTask(ask) => ask.valid(),
        ChatAction::CancelWait(ask) => ask.valid(),
        ChatAction::Remind(ask) => ask.task > 0 && ask.reason.len() <= 1024,
        ChatAction::MemoryRead { document, .. } => valid_id(document),
        ChatAction::MemorySave {
            document,
            revision,
            text,
            ..
        } => valid_id(document) && valid_id(revision) && text.len() <= MEMORY_BYTES,
        ChatAction::MemoryUndo { undo, .. } => valid_id(undo),
        ChatAction::AddImage { data, .. } => {
            data.len() <= journal::media::MAX_IMAGE.div_ceil(3) * 4
        }
        ChatAction::ReadImage { turn, id } => valid_id(turn) && id.len() == 160,
        ChatAction::SendMessage {
            request,
            text,
            images,
            ..
        } => {
            valid_id(request)
                && !request.starts_with("wake/")
                && !runner::wake::bound(request)
                && (!text.trim().is_empty() || !images.is_empty())
                && valid_images(images)
                && text.len() <= INPUT_BYTES
        }
        ChatAction::EndReply { turn, seq, .. } => valid_id(turn) && *seq > 0,
        ChatAction::ContinueReply { turn, .. } | ChatAction::Stop { turn, .. } => valid_id(turn),
        ChatAction::Updates { cursor } => valid_id(cursor),
        ChatAction::Search { query, before } => {
            !query.trim().is_empty() && query.len() <= 256 && *before != Some(0)
        }
        ChatAction::LocateMessage { turn, seq } => *seq > 0 && valid_id(turn),
        ChatAction::HandoffChat { target, .. } => valid_id(target),
        ChatAction::LocateTurn { seq: before } | ChatAction::Page { before } => *before > 0,
        _ => true,
    };
    if !valid
        || request.space_id.trim().is_empty()
        || request.chat_id.as_deref().is_some_and(|id| !valid_id(id))
    {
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
        let (context, preference, rights) =
            app.state::<WorkspaceService>().with_session(|session| {
                let (meta, root) = local_root(&session.model, &request.space_id)?;
                let pref = meta.orchestration.unwrap_or_default();
                if !space_allows(meta.orchestration, &request.action)
                    || request.activation_epoch != u64::from(pref.activation_epoch)
                {
                    return Err("stale_context".into());
                }
                let rights = match &caller {
                    Caller::Desktop(label) if meta.window() == label => OrchestrationGrant {
                        view: true,
                        assign: true,
                        approve: true,
                        manage: true,
                        stop: true,
                        ..Default::default()
                    },
                    Caller::Browser(scope) if scope.space_ids.contains(&meta.id) => app
                        .state::<WebRemoteState>()
                        .devices()
                        .orchestration_grant(&scope.device_id, scope.grant_epoch, &meta.id)
                        .filter(|grant| permitted(grant, &request.action))
                        .ok_or("not granted")?,
                    _ => return Err("not granted".into()),
                };
                Ok((
                    Context {
                        workspace: session.path.clone(),
                        space: SpaceKey {
                            id: meta.id.clone(),
                            root,
                        },
                        activation: request.activation_epoch,
                        caller,
                    },
                    meta.orchestration,
                    rights,
                ))
            })?;
        access::check(&app, &context, &request.action)?;
        // These checks take their own writer lock after a potentially lengthy read.
        // Validate the selected task at admission. Its result follows future handoffs.
        if let Some(id) = request.chat_id.as_deref() {
            let task = match &request.action {
                ChatAction::WaitTask(ask) if ask.trigger == WaitTrigger::Pull => Some(ask.task),
                ChatAction::ReadPull(ask) => Some(ask.task),
                ChatAction::Remind(ask) => Some(ask.task),
                _ => None,
            };
            if let Some(task) = task {
                let routes = journal::open(&context.workspace, &context.space)?.routes()?;
                if !routes.active(id) || routes.task(task) != id {
                    return Err("stale_context".into());
                }
            }
        }
        let scope = context.clone();
        let mut reply = match request.action {
            ChatAction::TaskActivity { task } => ChatReply::Activity {
                activity: super::worker_host::task_activity(&app, &context, task)?,
            },
            ChatAction::Look(edit) => runner::wake::look(&app, context, edit)?,
            ChatAction::WaitTask(ask) if ask.trigger == WaitTrigger::Pull => {
                runner::wake::wait_pull(&app, context, ask)?
            }
            ChatAction::ReadPull(ask) => runner::wake::read_pull(&app, context, ask)?,
            ChatAction::Remind(ask) => runner::wake::remind(&app, context, ask)?,
            action => runner::execute(&app, context, action, request.chat_id)?,
        };
        if let ChatReply::Snapshot {
            access: Some(access),
            ..
        } = &mut reply
        {
            access.apply_rights(preference, rights);
        }
        if let ChatReply::Snapshot {
            wake: Some(wake), ..
        } = &mut reply
        {
            runner::wake::describe(&app, &scope, wake)?;
        }
        Ok(reply)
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
pub(super) use policy::pending_actions;
mod registry;
pub(super) use registry::models::check_worker;
mod runner;
pub(super) use runner::chat_state::{held, pull_open, told, Told};
#[cfg(target_os = "linux")]
pub(crate) use runner::on_terminate;
pub(super) use runner::remove;
pub(super) use runner::wake::delegation;
pub(crate) use runner::wake::{permissions_changed, recheck, remember, shutdown, OWNER};
pub(super) use runner::wake::{report as wake_report, signal as wake_signal};

pub fn publish(app: &AppHandle, space: &SpaceKey, change: &ChatChanged) {
    wake_signal(&space.id);
    let stream = app.state::<super::StateStream>();
    let topic = format!("chat:{}", space.id);
    stream.publish(
        &topic,
        tyller_state::Change::Replace(serde_json::json!(change)),
    );
    stream.touch_remote_topic(&topic);
}

impl ChatAccess {
    fn apply_rights(&mut self, pref: Option<Orchestration>, grant: OrchestrationGrant) {
        let disabled = pref.is_some_and(|p| !p.enabled);
        let rights = &mut self.rights;
        rights.view = grant.view;
        rights.send &= grant.view && grant.assign && !disabled;
        rights.manage = grant.view && grant.manage;
        rights.stop &= grant.view && grant.stop && !disabled;
        rights.approve = grant.view && grant.approve;
        rights.terminal_mcp &= pref.is_some_and(|p| p.enabled);
        rights.delegate = rights.send && rights.approve && rights.terminal_mcp;
        self.delegation = if disabled {
            ChatDelegation::Disabled
        } else if !rights.send || !rights.approve {
            ChatDelegation::NotPermitted
        } else if rights.delegate {
            ChatDelegation::Available
        } else if !rights.manage {
            ChatDelegation::AskOwner
        } else if pref.is_none() {
            ChatDelegation::AllowWorkers
        } else {
            ChatDelegation::AllowCommands
        };
        if disabled {
            self.reason = Some(ChatReason::Disabled);
        } else if !rights.send {
            self.reason = Some(ChatReason::ViewOnly);
        }
        self.ready = self.reason.is_none();
        self.action = self.reason.map(|reason| match reason {
            ChatReason::ViewOnly => ChatRemedy::AskOwner,
            ChatReason::ReadOnly => ChatRemedy::CheckStorage,
            ChatReason::BridgeUnavailable => ChatRemedy::RestartApp,
            _ if !grant.manage => ChatRemedy::AskOwner,
            ChatReason::InstallChanged => ChatRemedy::RestartApp,
            ChatReason::AgentDisabled | ChatReason::LauncherUnavailable
                if self.agents.iter().any(|a| a.available) =>
            {
                ChatRemedy::ChooseAgent
            }
            _ => ChatRemedy::CheckSettings,
        });
    }
}

#[tauri::command]
pub(crate) async fn coordinator_add_image(
    webview: Webview,
    request: tauri::ipc::Request<'_>,
) -> Result<ChatReply, String> {
    let bytes =
        crate::modules::ipc_body::bytes_of(request.body(), image_ipc::FRAME, image_ipc::FRAME)?;
    let mut args = image_ipc::image_args(&bytes)?;
    let chat = serde_json::from_value(args["request"].take()).map_err(|_| "invalid_image")?;
    coordinator_chat(webview, chat).await
}

#[cfg(test)]
mod tests;
