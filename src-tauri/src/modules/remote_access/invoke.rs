//! The table of scoped commands a page may call.

use super::*;

impl SolidAccess {
    fn workspace_pane(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let (tab_id, action, expected) = parse_workspace_pane_args(args)?;
        let outcome = self
            .workspace_service()
            .remote_pane(&self.app, scope, tab_id, action, &expected)?;
        if outcome.split {
            self.open_vacant_leaves(
                &self.workspace_service(),
                &outcome.space_id,
                tab_id,
                outcome.blocks,
                None,
                (outcome.shell, outcome.cwd),
            );
        }
        Ok(serde_json::json!(outcome.leaf))
    }

    pub(super) async fn invoke_scoped(
        &self,
        scope: &AccessScope,
        cmd: &str,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        self.check_scope(scope)?;
        match cmd {
            "state_stream_open" => {
                let token = self.mint_document(scope);
                Ok(serde_json::Value::String(token))
            }
            "state_subscribe" | "state_unsubscribe" => {
                self.subscribe_toggle(scope, args, cmd == "state_subscribe")
            }
            "state_poll" => self.poll(args, scope).await,
            "workspace_command" => self.workspace_command(scope, args),
            "workspace_pane" => self.workspace_pane(scope, args),
            "workspace_path_open" => self.workspace_path_open(scope, args),
            "host_detached" => self.host_detached(scope),
            "host_stop_detached" => self.host_stop_detached(scope, args),
            "host_stop_all_detached" => self.host_stop_all_detached(scope, args),
            "host_reattach_detached" => self.host_reattach_detached(scope, args),
            "mcp_config_diagnostics" => self.mcp_config_diagnostics(scope, args).await,
            "mcp_config_read" => self.mcp_config_read(scope, args).await,
            "mcp_config_save" => self.mcp_config_save(scope, args).await,
            "agent_install" => self.agent_install(scope, args),
            "agent_acknowledge" => {
                self.scoped_doc_tokens(scope)?;
                let acknowledgement = serde_json::from_value(args["acknowledgement"].clone())
                    .map_err(|_| AccessError::invalid_request("invalid bell acknowledgement"))?;
                let panes = self.bell_panes(scope)?;
                super::super::agent_state::browser_acknowledge(
                    &self.app,
                    &scope.document_id,
                    &panes,
                    acknowledgement,
                )
                .map(|token| serde_json::json!(token))
                .map_err(|error| AccessError::denied(&error))
            }
            "agent_decision_respond" => {
                self.scoped_doc_tokens(scope)?;
                self.relay_label_of(scope)?;
                super::super::workspace_state::cli_decision::respond(&self.app, scope, args.clone())
            }
            "control_page_turn" => {
                self.scoped_doc_tokens(scope)?;
                let client =
                    super::super::control::page::client(scope, self.relay_label_of(scope)?);
                super::super::control::page::turn(&self.app, &client, args.clone())
            }
            "coordinator_chat" => {
                use super::super::workspace_state::{coordinator_bot, worker_host::Caller};
                self.scoped_doc_tokens(scope)?;
                let request = serde_json::from_value(args["request"].clone())
                    .map_err(|_| AccessError::invalid_request("invalid chat request"))?;
                let reply = coordinator_bot::dispatch(
                    self.app.clone(),
                    Caller::Browser(scope.clone()),
                    request,
                )
                .await
                .map_err(|reason| AccessError::denied(&reason))?;
                serde_json::to_value(reply).map_err(|_| AccessError::denied("chat unavailable"))
            }
            "orchestration_workers" => {
                use super::super::workspace_state::worker_host::{dispatch, Caller};
                self.scoped_doc_tokens(scope)?;
                let request = &args["request"];
                let service = self.workspace_service();
                let opening = request["action"]["kind"] == "resolveArtifact"
                    && args.get("open").and_then(|v| v.as_bool()) == Some(true);
                let stamp = opening.then(|| service.remote_stamp()).transpose()?;
                let mut reply = dispatch(
                    self.app.clone(),
                    Caller::Browser(scope.clone()),
                    request.clone(),
                )
                .await
                .map_err(|reason| AccessError::denied(&reason))?;
                if let Some(stamp) = stamp {
                    // A worker's checkout can be outside the Space. Only open the
                    // exact path the host just resolved, never a browser path.
                    let space = request["spaceId"]
                        .as_str()
                        .ok_or_else(|| AccessError::invalid_request("missing space"))?;
                    let path = reply["path"]
                        .as_str()
                        .ok_or_else(|| AccessError::not_found("File not found."))?;
                    self.check_scope(scope)?;
                    self.granted_local_root(scope, space)?;
                    self.use_shown_tab(scope, space)?;
                    let tab = tyller_state::workspace::OpenTab::launch_file(path.into());
                    let id = service
                        .remote_open_scoped_tab(&self.app, space, tab, true, &stamp)?
                        .ok_or_else(|| AccessError::not_found("File not found."))?;
                    self.select_for_scope(scope, space, id)?;
                    reply["opened"] = serde_json::json!(true);
                }
                Ok(reply)
            }
            "agent_usage_snapshot" => {
                use super::super::workspace_state::worker_host::Caller;
                self.scoped_doc_tokens(scope)?;
                super::super::workspace_state::usage::dispatch(
                    self.app.clone(),
                    Caller::Browser(scope.clone()),
                    args["request"].clone(),
                )
                .await
                .map_err(|reason| AccessError::denied(&reason))
            }
            "workspace_set_space_view" => {
                let caller = self.relay_label_of(scope)?;
                let id = args["spaceId"]
                    .as_str()
                    .ok_or_else(|| AccessError::invalid_request("missing spaceId"))?;
                let label = args["label"]
                    .as_str()
                    .ok_or_else(|| AccessError::invalid_request("missing label"))?;
                let grant = self
                    .app
                    .state::<WebRemoteState>()
                    .devices()
                    .has_app(&scope.device_id);
                authorize_space_view(scope, grant, &caller, id, label)?;
                let base = serde_json::from_value(args["base"].clone())
                    .map_err(|_| AccessError::invalid_request("invalid base"))?;
                let tokens = self.scoped_doc_tokens(scope)?;
                self.workspace_service()
                    .remote_transfer(&self.app, scope, id, label, &base)?;
                // The person moved it, so the page that had it needs no question.
                self.seen_spaces
                    .lock()
                    .unwrap()
                    .retain(|_, seen| seen != id);
                let mut docs = self.documents.lock().unwrap();
                for token in tokens {
                    if let Some(doc) = docs.get_mut(&token) {
                        if label == caller {
                            doc.selected_space = Some(id.into());
                            doc.focused_tab = None;
                        } else if doc.selected_space.as_deref() == Some(id) {
                            doc.selected_space = None;
                            doc.focused_tab = None;
                        }
                        doc.needs_snapshot = true;
                        doc.bump();
                    }
                }
                drop(docs);
                self.touch();
                Ok(serde_json::json!(0))
            }
            "workspace_leave_page" => {
                let label = self.relay_label_of(scope)?;
                let tokens = self.scoped_doc_tokens(scope)?;
                let leaving = |value: bool| {
                    let mut docs = self.documents.lock().unwrap();
                    for token in &tokens {
                        if let Some(doc) = docs.get_mut(token) {
                            doc.leaving = value;
                        }
                    }
                };
                // First, or this page's own poll takes the spaces back.
                leaving(true);
                let stay = self
                    .workspace_service()
                    .remote_leave_page(&self.app, &label);
                if !matches!(stay, Ok(0)) {
                    leaving(false);
                }
                Ok(serde_json::json!(stay?))
            }
            "explorer_open" => self.explorer_open(scope, args).await,
            "explorer_set_expanded" | "explorer_refresh" | "explorer_set_preferences" => {
                self.explorer_action(scope, cmd, args).await
            }
            "sys_resource_snapshot" => self.sys_resource_snapshot(scope, args).await,
            "fs_read_file_scoped" => self.fs_read_file_scoped(scope, args),
            "scm_open_scoped" => self.scm_open_scoped(scope, args),
            "git_diff_scoped" => self.git_diff_scoped(scope, args).await,
            "task_worktree_view" | "task_worktree_action" => {
                use crate::modules::git::task_worktree::view;
                let space = args["spaceId"]
                    .as_str()
                    .ok_or_else(|| AccessError::invalid_request("Missing Space"))?;
                let (root, _) = self.granted_local_root(scope, space)?;
                if args["repoRoot"].as_str() != Some(root.as_str()) {
                    return Err(AccessError::denied("Worktree Space changed"));
                }
                let result = if cmd == "task_worktree_view" {
                    view::task_worktree_view(root, space.into(), self.app.clone())
                        .await
                        .map(|v| serde_json::json!(v))
                } else {
                    browser_full_access(&self.app, scope)?;
                    let request = serde_json::from_value(args["request"].clone())
                        .map_err(|_| AccessError::invalid_request("Invalid worktree request"))?;
                    view::task_worktree_action(root, space.into(), request, self.app.clone())
                        .await
                        .map(|v| serde_json::json!(v))
                };
                self.check_scope(scope)?;
                result.map_err(|e| AccessError::invalid_request(&e))
            }
            "fs_list_dirs_scoped" => self.fs_list_dirs_scoped(scope, args),
            _ => Err(AccessError::invalid_request("unknown scoped command")),
        }
    }

    /// The Install button of `/app/`: a tab in the Space this page shows.
    fn agent_install(
        &self,
        scope: &AccessScope,
        args: &serde_json::Value,
    ) -> Result<serde_json::Value, AccessError> {
        let refused = |error: String| AccessError::invalid_request(&error);
        let tokens = self.scoped_doc_tokens(scope)?;
        let space_id = self.shown_space(scope, &tokens)?;
        if !scope.space_ids.contains(&space_id) {
            return Err(AccessError::not_found("space not granted"));
        }
        let service = self.workspace_service();
        let env = service.space_root_env(&space_id).unwrap_or_default().1;
        let install = super::super::agent_install::Install::request(
            &self.app,
            args["agent"].as_str().unwrap_or(""),
            &env,
            args["update"] == true,
        )
        .map_err(refused)?;
        let (stamp, _) = service
            .pane_snapshot()
            .map_err(|error| refused(error.message))?;
        let tab = super::super::agent_install::tab();
        let tab_id = service
            .remote_open_scoped_tab(&self.app, &space_id, tab, true, &stamp)?
            .ok_or_else(|| refused("No tab was opened.".into()))?;
        self.open_vacant_leaf(&service, &space_id, tab_id, false);
        self.select_for_scope(scope, &space_id, tab_id)?;
        install.run(self.app.clone(), space_id, tab_id);
        Ok(serde_json::Value::Null)
    }
}

/// Args object with exactly the allowed string keys; anything else is a
/// caller bug, per the scoped contract.
pub(super) fn string_args(
    args: &serde_json::Value,
    keys: &[&str],
) -> Result<Vec<String>, AccessError> {
    let obj = args
        .as_object()
        .ok_or_else(|| AccessError::invalid_request("unexpected argument"))?;
    if obj.keys().any(|k| !keys.contains(&k.as_str())) {
        return Err(AccessError::invalid_request("unexpected argument"));
    }
    keys.iter()
        .map(|key| {
            obj.get(*key)
                .and_then(|v| v.as_str())
                .map(str::to_string)
                .ok_or_else(|| AccessError::invalid_request(&format!("missing {key}")))
        })
        .collect()
}

/// Exactly one allowed key, `spaceId`.
pub(super) fn only_string_arg(args: &serde_json::Value, key: &str) -> Result<String, AccessError> {
    string_args(args, &[key]).map(|mut values| values.remove(0))
}

fn parse_workspace_pane_args(
    args: &serde_json::Value,
) -> Result<
    (
        u32,
        tyller_state::workspace::pane::PaneAction,
        tyller_state::workspace::Stamp,
    ),
    AccessError,
> {
    let tab_id = args
        .get("tabId")
        .and_then(|v| v.as_u64())
        .and_then(|v| u32::try_from(v).ok())
        .ok_or_else(|| AccessError::invalid_request("missing tabId"))?;
    let action = args
        .get("action")
        .cloned()
        .and_then(|value| {
            serde_json::from_value::<tyller_state::workspace::pane::PaneAction>(value).ok()
        })
        .ok_or_else(|| AccessError::invalid_request("invalid action"))?;
    let (boot, rev) = scoped::parse_base(
        args.get("base")
            .ok_or_else(|| AccessError::invalid_request("missing base"))?,
    )?;
    let expected = tyller_state::workspace::Stamp {
        boot_id: tyller_state::workspace::BootId(boot),
        rev: rev.to_string(),
    };
    Ok((tab_id, action, expected))
}
