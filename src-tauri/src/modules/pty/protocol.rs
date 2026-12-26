//! The `tyller-pty` custom URI scheme: the HTTP-shaped edge of the PTY hub.
//!
//! `POST /poll` is held open until output is due; `POST /ack` applies
//! acknowledgements and returns at once. Both carry the stream token from
//! `pty_stream_open` in their binary body (see `wire`).
//!
//! Any frame in the webview can reach this scheme, including a preview iframe
//! showing an arbitrary web page, so a request is admitted (see `gate`) before
//! it may touch the hub: its `Origin` must be the application's own, its body
//! must be of legal size and framing, and its token must be the live one for
//! the requesting webview. Only the page's own frame can invoke the command
//! that issues the token. Responses name the allowed origin, never `*`.
//!
//! Frontend URL (see `convertFileSrc`): `tyller-pty://localhost/poll` on
//! macOS and Linux, `http://tyller-pty.localhost/poll` on Windows.

use std::sync::Arc;

use tauri::http::{self, header, HeaderValue, StatusCode};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

use super::gate::{admit, Admission, AllowedOrigins, Incoming};
use super::hub::{Command, Hub, Reply};
use super::PtyState;

fn http_response(status: u16, body: Vec<u8>, origin: Option<&str>) -> http::Response<Vec<u8>> {
    crate::modules::stream_admission::http_response(
        status,
        body,
        origin,
        "application/octet-stream",
    )
}

struct TauriReply {
    responder: UriSchemeResponder,
    origin: Option<Arc<str>>,
}

impl Reply for TauriReply {
    fn send(self: Box<Self>, status: u16, body: Vec<u8>) {
        self.responder
            .respond(http_response(status, body, self.origin.as_deref()));
    }
}

/// Registered with `register_asynchronous_uri_scheme_protocol("tyller-pty", ..)`.
/// Runs on the webview's main thread, so it only admits and enqueues; the
/// hub thread does the work and answers through the responder.
pub fn stream_protocol<R: Runtime>(
    ctx: UriSchemeContext<'_, R>,
    request: http::Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = ctx.app_handle();
    let Some(state) = app.try_state::<PtyState>() else {
        responder.respond(http_response(
            503,
            b"PTY transport unavailable".to_vec(),
            None,
        ));
        return;
    };
    let origins = state.origins.get_or_init(|| {
        AllowedOrigins::for_app(
            app.config().build.dev_url.as_ref(),
            tauri::is_dev(),
            cfg!(windows),
        )
    });
    dispatch(
        &state.hub,
        origins,
        &Incoming {
            label: ctx.webview_label(),
            method: request.method(),
            path: request.uri().path(),
            origin: request
                .headers()
                .get(header::ORIGIN)
                .map(HeaderValue::as_bytes),
            body: request.body(),
        },
        |origin| Box::new(TauriReply { responder, origin }),
    );
}

/// Relay entry for the browser `/app` scheme route: same admission gate
/// and hub dispatch as the native `tyller-pty` scheme, with the caller's
/// relay label as the webview label and an in-memory reply instead of a
/// `UriSchemeResponder`. Used by `web_remote::app::schemes`.
pub(crate) fn relay_dispatch(
    app: &tauri::AppHandle,
    label: &str,
    method: &str,
    path: &str,
    origin: Option<&[u8]>,
    body: &[u8],
) -> Option<(u16, Vec<u8>)> {
    type CapturedResponse = (u16, Vec<u8>);
    struct CaptureReply {
        slot: Arc<std::sync::Mutex<Option<CapturedResponse>>>,
    }
    impl Reply for CaptureReply {
        fn send(self: Box<Self>, status: u16, body: Vec<u8>) {
            *self.slot.lock().unwrap() = Some((status, body));
        }
    }
    let state = app.try_state::<PtyState>()?;
    let origins = state.origins.get_or_init(|| {
        AllowedOrigins::for_app(
            app.config().build.dev_url.as_ref(),
            tauri::is_dev(),
            cfg!(windows),
        )
    });
    let slot = Arc::new(std::sync::Mutex::new(None));
    let parsed_method = method
        .parse::<tauri::http::Method>()
        .unwrap_or(tauri::http::Method::POST);
    let incoming = Incoming {
        label,
        method: &parsed_method,
        path,
        origin,
        body,
    };
    match admit(origins, state.hub.tokens(), &incoming) {
        Admission::Preflight { .. } => Some((StatusCode::NO_CONTENT.as_u16(), Vec::new())),
        Admission::Reject {
            status, message, ..
        } => Some((status.as_u16(), message.as_bytes().to_vec())),
        Admission::Forward {
            endpoint,
            request,
            origin: _,
        } => {
            state.hub.submit(Command::Request {
                label: Arc::from(label),
                endpoint,
                request,
                reply: Box::new(CaptureReply {
                    slot: Arc::clone(&slot),
                }),
            });
            // Ack replies immediately; Poll is normally held open until
            // output is due. The relay route is a request/response hop,
            // so bound the wait and return an empty 204 on timeout
            // (the client re-polls).
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(500);
            loop {
                if let Some(done) = slot.lock().unwrap().take() {
                    return Some(done);
                }
                if std::time::Instant::now() >= deadline {
                    return Some((StatusCode::NO_CONTENT.as_u16(), Vec::new()));
                }
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
    }
}

/// Answers refusals here and hands only admitted requests to the hub, so a
/// request that is not allowed never wakes its thread.
fn dispatch(
    hub: &Hub,
    origins: &AllowedOrigins,
    incoming: &Incoming<'_>,
    reply: impl FnOnce(Option<Arc<str>>) -> Box<dyn Reply>,
) {
    match admit(origins, hub.tokens(), incoming) {
        Admission::Preflight { origin } => {
            reply(Some(origin)).send(StatusCode::NO_CONTENT.as_u16(), Vec::new());
        }
        Admission::Reject {
            status,
            message,
            origin,
        } => reply(origin).send(status.as_u16(), message.as_bytes().to_vec()),
        Admission::Forward {
            endpoint,
            request,
            origin,
        } => hub.submit(Command::Request {
            label: Arc::from(incoming.label),
            endpoint,
            request,
            reply: reply(Some(origin)),
        }),
    }
}

#[cfg(test)]
#[path = "tests/protocol.rs"]
mod tests;
