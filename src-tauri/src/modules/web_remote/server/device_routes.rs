//! Pairing a browser, and forgetting it.

use super::*;

/**
 * Deleting another paired device from a browser. The user decided a device
 * with the app grant may do this; it may never delete itself, and grants and
 * pairing stay desktop-only.
 */
#[derive(Deserialize)]
struct ForgetDeviceRequest {
    id: String,
}

pub(super) async fn devices_forget(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let Some(caller) = caller(deps, request.headers()) else {
        return secure(text(StatusCode::UNAUTHORIZED, "Pair this device first."));
    };
    if !caller.grant.app {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device may not manage other devices.",
        ));
    }
    let body = match read_body(request, 4096).await {
        Ok(body) => body,
        Err(response) => return *response,
    };
    let Ok(request) = serde_json::from_slice::<ForgetDeviceRequest>(&body) else {
        return secure(text(StatusCode::BAD_REQUEST, "Unknown device."));
    };
    let id = request.id.trim();
    if id.is_empty() {
        return secure(text(StatusCode::BAD_REQUEST, "Unknown device."));
    }
    if id == caller.id {
        return secure(text(
            StatusCode::FORBIDDEN,
            "This device can't remove itself.",
        ));
    }
    if !deps.devices.revoke(id) {
        return secure(text(StatusCode::NOT_FOUND, "No such device."));
    }
    if let Some(relay) = &deps.relay {
        relay.close_for_device(id);
    }
    if let Some(audit) = &deps.audit {
        audit.record(
            &caller.id,
            &caller.name,
            "remote_device_forget",
            CommandClass::Control,
        );
    }
    secure(json(StatusCode::OK, &serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PairRequest {
    code: String,
    device_name: String,
}

pub(super) async fn pair(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let peer_loopback = request
        .extensions()
        .get::<PeerAddr>()
        .is_some_and(|peer| peer.0.ip().is_loopback());
    let body = match read_body(request, 4096).await {
        Ok(body) => body,
        Err(response) => return *response,
    };
    let Ok(pairing) = serde_json::from_slice::<PairRequest>(&body) else {
        return secure(text(StatusCode::BAD_REQUEST, "Expected a code and a name."));
    };
    let name = pairing.device_name.trim();
    if name.is_empty() {
        return secure(text(StatusCode::BAD_REQUEST, "Give this device a name."));
    }
    let all_spaces = deps.access.all_space_ids();
    let code_full = match deps.pairing.consume(&pairing.code, !all_spaces.is_empty()) {
        Ok(full) => full,
        Err(error @ crate::modules::web_remote::devices::PairError::NotReady) => {
            return secure(text(StatusCode::SERVICE_UNAVAILABLE, error.message()));
        }
        Err(error) => return secure(text(StatusCode::FORBIDDEN, error.message())),
    };
    // Production pairings start watch-only; a desktop admin widens grants.
    // The single disclosed exception is the env-gated QA fixture above
    // (loopback bind + loopback peer + exact seeded code). A headless host's
    // first-device code gets Grant::ALL and every existing Space while, under
    // the same lock as adding the device, no stored device already has it.
    // Pairing issuance/grant admin stays native-only and is never promoted
    // here by request data.
    let grant_all = qa_grant_all(deps, peer_loopback, &pairing.code);
    let (info, token) = if grant_all {
        deps.devices.add_with_grant_and_spaces(
            name,
            Grant::ALL,
            deps.qa_space_ids.clone(),
        )
    } else if code_full {
        deps.devices.add_first_full(name, true, all_spaces)
    } else {
        deps.devices.add_with_grant_and_spaces(
            name,
            Grant::default(),
            std::collections::BTreeSet::new(),
        )
    };
    let _ = &info;
    let mut response = secure(json(StatusCode::OK, &info));
    let cookie = cookie_header(&token, deps.https);
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        response.headers_mut().insert(SET_COOKIE, value);
    }
    log::info!("remote device paired: {}", info.name);
    response
}

pub(super) fn cookie_header(token: &str, secure: bool) -> String {
    let secure = if secure { "; Secure" } else { "" };
    format!("{DEVICE_COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=31536000{secure}")
}

pub(super) fn device_json_assigned(caller: &Caller, assigned: bool) -> serde_json::Value {
    serde_json::json!({
        "id": caller.id,
        "name": caller.name,
        "grant": {
            "input": caller.grant.input,
            "tabs": caller.grant.tabs,
            "app": caller.grant.app,
        },
        "assigned": assigned,
    })
}
