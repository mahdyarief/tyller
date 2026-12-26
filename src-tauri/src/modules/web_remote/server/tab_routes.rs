//! The tab list: its stream and its actions.

use super::*;

/// The whole registry, on connect and on every change. A heartbeat keeps the
/// connection open through idle proxies, and a revocation ends the stream at
/// once instead of waiting for the next request.
pub(super) fn tabs_stream_doc(
    deps: &Deps,
    headers: &hyper::header::HeaderMap,
    document: &str,
    session: &str,
) -> Response<Body> {
    let Some(caller) = caller(deps, headers) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    // Strict: a stream always carries a valid document nonce. An empty
    // session means the monitor; a nonempty one binds the full-app session.
    if !crate::modules::web_remote::access::valid_document_nonce(document) {
        return secure(text(
            StatusCode::BAD_REQUEST,
            "Missing or invalid document.",
        ));
    }
    let scope = scope_from(deps, &caller, headers);
    let scope = super::super::access::AccessScope {
        document_id: document.to_string(),
        session_id: session.to_string(),
        ..scope
    };
    let session_opt = if session.is_empty() {
        None
    } else {
        Some(session)
    };
    if !deps
        .documents
        .bind_for(document, &caller.id, caller.grant_epoch, session_opt)
    {
        return secure(text(
            StatusCode::FORBIDDEN,
            "Monitor document is not bound to this device.",
        ));
    }
    let access = deps.access.clone();
    // DenyAll (tests/legacy without integrator) serves an empty scoped
    // snapshot; a real provider errors here and the device is unassigned.
    let initial = match access.snapshot(&scope) {
        Ok(snap) => snap,
        Err(error) => {
            if !access.current(&scope) && error.code != "unassigned" {
                return access_error_response(error, 0);
            }
            crate::modules::web_remote::tabs::TabSnapshot {
                version: 1,
                tabs: Vec::new(),
            }
        }
    };
    let _ = &initial;
    let (tx, rx) = mpsc::channel(sse::STREAM_BUFFER);
    let documents = deps.documents.clone();
    let doc_owned = document.to_string();
    let devices = deps.devices.clone();
    let device_id = caller.id.clone();
    let scope_owned = scope.clone();
    let generation = documents.open(&doc_owned);
    let guard = sse::ViewerGuard::open(&deps.viewers);
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        // Subscribe before first read so no change is lost (contract).
        let mut changes = access.subscribe_changes();
        let mut device_updates = devices.subscribe();
        let mut heartbeat = tokio::time::interval(sse::HEARTBEAT);
        heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        heartbeat.tick().await;
        let mut last_version: Option<u64> = None;
        let send_snapshot = |tx: &mpsc::Sender<sse::Item>, last: &mut Option<u64>| {
            // Recompute per subscriber; never a shared/global snapshot.
            let mut scope = scope_owned.clone();
            // A space the page made is granted only after this stream opened.
            if let Some(spaces) = devices.granted_spaces(&device_id, scope.grant_epoch) {
                scope.space_ids = spaces;
            }
            let snap = match access.snapshot(&scope) {
                Ok(snap) => snap,
                Err(error) => {
                    let data = serde_json::json!({"code": error.code}).to_string();
                    sse::send(tx, sse::event(None, "access", &data));
                    return false;
                }
            };
            if *last == Some(snap.version) {
                return true;
            }
            *last = Some(snap.version);
            let Ok(data) = serde_json::to_string(&snap) else {
                return true;
            };
            let enqueued = sse::send(tx, sse::event(None, "tabs", &data));
            if enqueued {
                documents.note_delivered(&doc_owned, snap.version);
            }
            true
        };
        if !send_snapshot(&tx, &mut last_version) {
            // scope already gone: access event sent, close now.
        } else {
            loop {
                tokio::select! {
                            _ = tx.closed() => { break },
                            _ = heartbeat.tick() => {
                                if !access.current(&scope_owned) {
                                    let data = serde_json::json!({"code":"grant_changed"}).to_string();
                                    sse::send(&tx, sse::event(None, "access", &data));
                                    break;
                                }
                                let _ = sse::send(&tx, sse::comment("ping"));
                            },
                            changed = changes.changed() => {
                                if changed.is_err() {
                                    break;
                                }
                                if !access.current(&scope_owned) {
                                    let data = serde_json::json!({"code":"grant_changed"}).to_string();
                                    sse::send(&tx, sse::event(None, "access", &data));
                                    break;
                                }
                if !send_snapshot(&tx, &mut last_version) {
                                    break;
                                }
                            }
                            _ = device_updates.changed() => {
                                if !devices.contains(&device_id) || !access.current(&scope_owned) {
                                    let data = serde_json::json!({"code":"grant_changed"}).to_string();
                                    sse::send(&tx, sse::event(None, "access", &data));
                                    break;
                                }
                                if !send_snapshot(&tx, &mut last_version) {
                                    break;
                                }
                            }
                        }
            }
        }
        if let Some(gen) = generation {
            documents.close(&doc_owned, gen);
        }
    });
    secure(sse::response(rx))
}

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
enum TabActionRequest {
    New {
        #[serde(rename = "spaceId")]
        space_id: String,
        #[serde(default)]
        mode: String,
        #[serde(default)]
        shell: Option<String>,
    },
    /// An agent group: needs the input grant too, since it types `command`.
    Agents {
        #[serde(rename = "spaceId")]
        space_id: String,
        title: String,
        instances: u8,
        command: String,
    },
    Close {
        /// Accepted for one release: ids are process-wide now, so the window
        /// only says where the browser saw the tab.
        #[serde(default)]
        window: String,
        #[serde(rename = "tabId")]
        tab_id: u32,
        /// Bypass the dirty/busy confirmation requirement.
        #[serde(default)]
        confirmed: bool,
        /// The whole main tab that holds the tab.
        #[serde(default)]
        group: bool,
        /// The host the page saw the tab on. Absent from the monitor.
        #[serde(default, rename = "bootId")]
        boot_id: Option<String>,
    },
}

/// The process performs the action against the store and the shells. A new tab
/// gets an id minted here and is rendered by the window that shows the space;
/// a closed tab takes its shells with it, whoever was showing it.
pub(super) fn scope_from(
    _deps: &Deps,
    caller: &Caller,
    headers: &hyper::header::HeaderMap,
) -> super::super::access::AccessScope {
    let doc = headers
        .get(crate::modules::web_remote::http_rules::DOCUMENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let session_hdr = headers
        .get("x-tyller-session")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    super::super::access::AccessScope {
        device_id: caller.id.clone(),
        tab: String::new(),
        session_id: session_hdr,
        document_id: doc,
        grant_epoch: caller.grant_epoch,
        space_ids: caller.space_ids.clone(),
    }
}

pub(super) fn check_document(
    deps: &Deps,
    caller: &Caller,
    scope: &super::super::access::AccessScope,
) -> Option<Response<Body>> {
    // Session is validated explicitly, never as a wildcard: an empty
    // session id is the monitor, a nonempty one must match the binding.
    let session_opt = if scope.session_id.is_empty() {
        None
    } else {
        Some(scope.session_id.as_str())
    };
    if scope.document_id.is_empty()
        || !crate::modules::web_remote::access::valid_document_nonce(&scope.document_id)
        || !deps.documents.valid(
            &scope.document_id,
            &caller.id,
            caller.grant_epoch,
            session_opt,
        )
    {
        return Some(secure(text(
            StatusCode::FORBIDDEN,
            "Monitor document is not bound to this device.",
        )));
    }
    if !deps.access.current(scope) {
        return Some(secure(text(
            StatusCode::FORBIDDEN,
            "This device no longer has access.",
        )));
    }
    None
}

fn scoped_current(
    deps: &Deps,
    scope: &super::super::access::AccessScope,
) -> Option<crate::modules::web_remote::tabs::TabSnapshot> {
    deps.access.snapshot(scope).ok()
}

fn version_value(headers: &hyper::header::HeaderMap) -> Result<Option<u64>, ()> {
    let Some(raw) = headers
        .get(crate::modules::web_remote::http_rules::VERSION_HEADER)
        .and_then(|v| v.to_str().ok())
    else {
        return Ok(None);
    };
    raw.trim().parse::<u64>().map(Some).map_err(|_| ())
}

pub(super) async fn tabs_action(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.tabs {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may not change tabs.",
        ));
    }
    let headers = request.headers().clone();
    let body = match read_body(request, 4096).await {
        Ok(body) => body,
        Err(response) => return *response,
    };
    let Ok(action) = serde_json::from_slice::<TabActionRequest>(&body) else {
        return secure(text(StatusCode::BAD_REQUEST, "Unknown tab action."));
    };
    // Ids and versions start again with the host, and it knows no page from
    // before: such a page may name a tab it never saw.
    if let TabActionRequest::Close {
        boot_id: Some(seen),
        ..
    } = &action
    {
        if deps.access.boot_id().as_ref() != Some(seen) {
            return access_error_response(super::super::access::AccessError::tab_gone(), 0);
        }
    }
    let scope = scope_from(deps, &caller, &headers);
    if let Some(r) = check_document(deps, &caller, &scope) {
        return r;
    }
    // Header must equal BOTH the document-delivered version and the
    // current scoped version (contract). Missing header -> 400.
    let presented = match version_value(&headers) {
        Ok(Some(0)) => {
            return secure(json(
                StatusCode::CONFLICT,
                &serde_json::json!({"code":"stale_revision","message":"Tab snapshot is stale.","version":0}),
            ))
        }
        Ok(Some(v)) => v,
        Ok(None) => return secure(text(StatusCode::BAD_REQUEST, "Missing X-Tyller-Version.")),
        Err(()) => {
            return secure(text(StatusCode::BAD_REQUEST, "Invalid X-Tyller-Version."));
        }
    };
    let current = match scoped_current(deps, &scope) {
        Some(snap) => snap,
        None => {
            return secure(text(
                StatusCode::FORBIDDEN,
                "This device no longer has access.",
            ))
        }
    };
    let delivered = deps.documents.delivered(&scope.document_id);
    if !matches!(delivered, Some(d) if d > 0 && d == presented && presented == current.version) {
        return secure(json(
            StatusCode::CONFLICT,
            &serde_json::json!({"code":"stale_revision","message":"Tab snapshot is stale.","version":current.version}),
        ));
    }
    let expected_version = presented;
    match action {
        TabActionRequest::New {
            space_id,
            shell: Some(shell),
            ..
        } => match deps
            .access
            .open_shell_tab(&scope, &space_id, &shell, expected_version)
        {
            Ok(tab_id) => secure(json(
                StatusCode::OK,
                &serde_json::json!({ "ok": true, "tabId": tab_id }),
            )),
            Err(error) => access_error_response(error, current.version),
        },
        TabActionRequest::New { space_id, mode, .. } => {
            let mode = match mode.as_str() {
                "blocks" => "blocks",
                "private" => "private",
                _ => "terminal",
            };
            let result = deps.access.tab_action(
                &scope,
                "new",
                Some(&space_id),
                None,
                mode,
                expected_version,
                false,
            );
            match result {
                Ok(Some(tab_id)) => secure(json(
                    StatusCode::OK,
                    &serde_json::json!({ "ok": true, "tabId": tab_id }),
                )),
                Ok(None) => secure(text(
                    StatusCode::NOT_FOUND,
                    "No window shows that workspace.",
                )),
                Err(error) => access_error_response(error, current.version),
            }
        }
        TabActionRequest::Agents {
            space_id,
            title,
            instances,
            command,
        } => {
            if !caller.grant.input {
                return secure(text(
                    StatusCode::FORBIDDEN,
                    "This device may watch but not type.",
                ));
            }
            match deps.access.launch_agents(
                &scope,
                &space_id,
                &title,
                instances,
                &command,
                expected_version,
            ) {
                Ok(tab_id) => secure(json(
                    StatusCode::OK,
                    &serde_json::json!({ "ok": true, "tabId": tab_id }),
                )),
                Err(error) => access_error_response(error, current.version),
            }
        }
        TabActionRequest::Close {
            window,
            tab_id,
            confirmed,
            group,
            ..
        } => {
            log::debug!("monitor close of tab {tab_id} (reported from {window})");
            let result = deps.access.tab_action(
                &scope,
                "close",
                None,
                Some(tab_id),
                if group { "group" } else { "" },
                expected_version,
                confirmed,
            );
            match result {
                Ok(_) => secure(json(
                    StatusCode::OK,
                    &serde_json::json!({ "ok": true, "tabId": tab_id }),
                )),
                Err(error) => access_error_response(error, current.version),
            }
        }
    }
}
