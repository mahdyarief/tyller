//! `/api/app/session`: opening the relay session of a tab.

use super::*;

#[derive(Deserialize)]
struct SessionRequest {
    #[serde(default)]
    session: Option<String>,
    /// The `/app` tab id this page kept from an earlier load.
    #[serde(default)]
    tab: Option<String>,
}

pub(super) fn refused_session(err: SessionError) -> Response<Body> {
    match err {
        SessionError::TooManyTabs(cap) => secure(text(
            StatusCode::CONFLICT,
            &format!("This browser already has {cap} Tyller tabs open. Close one, then reload."),
        )),
        SessionError::TooManySessions => secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            &format!(
                "Tyller already serves {MAX_RELAY_SESSIONS} browser tabs. Close one, then reload."
            ),
        )),
        SessionError::NotFound => secure(text(StatusCode::NOT_FOUND, "Session not found.")),
        SessionError::HostFailed(err) => secure(text(StatusCode::INTERNAL_SERVER_ERROR, &err)),
    }
}

pub(crate) async fn handle_session(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.app {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may not open the full app.",
        ));
    }
    let Some(relay) = &deps.relay else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Relay sessions are unavailable.",
        ));
    };
    if let Some(limiter) = &deps.rate_limit {
        if !limiter.check(&caller.id) {
            return secure(text(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many commands; slow down.",
            ));
        }
    }
    // Over HTTP/1.1 a browser opens six connections to a host and each tab
    // keeps two; HTTPS multiplexes them.
    let tab_cap = if transport_for(deps, &request) == Transport::Https {
        MAX_APP_TABS_HTTPS
    } else {
        MAX_APP_TABS_HTTP
    };
    // Assigned check: access provider injected via Deps must have >=1 live space.
    {
        let probe = crate::modules::web_remote::access::AccessScope {
            device_id: caller.id.clone(),
            tab: String::new(),
            session_id: String::new(),
            document_id: String::new(),
            grant_epoch: caller.grant_epoch,
            space_ids: caller.space_ids.clone(),
        };
        if let Some(error) = deps.access.refusal(&probe) {
            return super::super::super::server::access_error_response(error, 0);
        }
    }
    let doc_hdr = request
        .headers()
        .get(crate::modules::web_remote::http_rules::DOCUMENT_HEADER)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !crate::modules::web_remote::access::valid_document_nonce(&doc_hdr) {
        return super::super::super::server::access_error_response(
            crate::modules::web_remote::access::AccessError::invalid_request(
                "missing or invalid document",
            ),
            0,
        );
    }
    let body = match read_limited(request.into_body(), 4096).await {
        Ok(b) => b,
        Err(resp) => return *resp,
    };
    let (requested, tab) = if body.is_empty() {
        (None, None)
    } else {
        serde_json::from_slice::<SessionRequest>(&body)
            .map(|r| (r.session, r.tab))
            .unwrap_or_default()
    };
    match relay
        .create_or_reuse_scoped(
            &caller.id,
            tab.as_deref(),
            requested.as_deref(),
            tab_cap,
            &doc_hdr,
            caller.grant_epoch,
        )
        .await
    {
        Ok(info) => secure(json(
            StatusCode::OK,
            &serde_json::json!({
                "id": info.id,
                "label": info.label,
                "tab": info.tab,
                // Nobody is at the host: the browser takes over its spaces.
                "headless": super::super::super::is_headless(),
                "deviceName": caller.name,
                // A public revision for tab-local drafts, never a grant of access.
                "grantEpoch": caller.grant_epoch.to_string(),
                "grant": {"app": caller.grant.app, "input": caller.grant.input, "tabs": caller.grant.tabs},
            }),
        )),
        Err(err) => refused_session(err),
    }
}
