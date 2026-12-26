//! Sandboxed HTML preview served over a custom URI scheme.
//!
//! Preview content is published from the renderer (the live editor buffer), not
//! read from disk by the scheme handler. Tokens are unguessable, scoped to the
//! publishing webview, and consumed on first successful load so a stale token
//! cannot be reused from another document or window.

use std::collections::HashMap;
use std::sync::Mutex;

use tauri::http::{Request, Response};
use tauri::{Manager, Runtime, UriSchemeContext, UriSchemeResponder};

const MAX_PREVIEW_BYTES: usize = 8 * 1024 * 1024;
const MAX_PREVIEWS: usize = 32;

const CSP: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval'; style-src 'unsafe-inline' https:; font-src data: https:; img-src data: blob: https:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; object-src 'none'";

const CSP_STATIC: &str = "default-src 'none'; script-src 'none'; style-src 'unsafe-inline' https:; font-src data: https:; img-src data: blob: https:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; object-src 'none'";

const CSP_TRUSTED: &str = "default-src 'none'; script-src 'unsafe-inline' 'unsafe-eval' https: data:; style-src 'unsafe-inline' https:; font-src data: https:; img-src data: blob: https:; connect-src 'none'; form-action 'none'; base-uri 'none'; frame-src 'none'; object-src 'none'";

fn policy(scripts: bool, trusted: bool) -> &'static str {
    match (scripts, trusted) {
        (false, _) => CSP_STATIC,
        (true, false) => CSP,
        (true, true) => CSP_TRUSTED,
    }
}

struct Preview {
    owner: String,
    sequence: u64,
    html: Vec<u8>,
    csp: &'static str,
}

#[derive(Default)]
pub struct HtmlPreviews {
    state: Mutex<PreviewState>,
}

#[derive(Default)]
struct PreviewState {
    entries: HashMap<String, Preview>,
    next_sequence: u64,
}

#[tauri::command]
#[specta::specta]
pub async fn fs_publish_html(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    html: String,
    scripts: Option<bool>,
    trusted: Option<bool>,
) -> Result<String, String> {
    let csp = policy(scripts.unwrap_or(false), trusted.unwrap_or(false));
    let bytes = html.into_bytes();
    if bytes.len() > MAX_PREVIEW_BYTES {
        return Err(format!(
            "HTML preview is limited to {} MB.",
            MAX_PREVIEW_BYTES / 1024 / 1024
        ));
    }
    let owner = webview.label().to_owned();
    let token = random_token()?;
    let key = format!("{owner}:{token}");
    let state = app.state::<HtmlPreviews>();
    {
        let mut previews = state
            .state
            .lock()
            .map_err(|_| "HTML preview state is unavailable".to_string())?;
        previews.next_sequence += 1;
        let sequence = previews.next_sequence;
        previews.entries.insert(
            key,
            Preview {
                owner,
                sequence,
                html: bytes,
                csp,
            },
        );
        if previews.entries.len() > MAX_PREVIEWS {
            let mut keys: Vec<(String, u64)> = previews
                .entries
                .iter()
                .map(|(key, preview)| (key.clone(), preview.sequence))
                .collect();
            keys.sort_unstable_by_key(|(_, sequence)| *sequence);
            for (key, _) in keys.into_iter().take(previews.entries.len() - MAX_PREVIEWS) {
                previews.entries.remove(&key);
            }
        }
    }
    Ok(token)
}

#[tauri::command]
#[specta::specta]
pub async fn fs_drop_html(
    app: tauri::AppHandle,
    webview: tauri::Webview,
    token: String,
) -> Result<(), String> {
    if !is_token(&token) {
        return Err("invalid preview token".to_string());
    }
    let token = token.to_ascii_lowercase();
    let key = format!("{}:{token}", webview.label());
    let state = app.state::<HtmlPreviews>();
    let mut previews = state
        .state
        .lock()
        .map_err(|_| "HTML preview state is unavailable".to_string())?;
    previews.entries.remove(&key);
    Ok(())
}

pub fn serve<R: Runtime>(
    context: UriSchemeContext<'_, R>,
    request: Request<Vec<u8>>,
    responder: UriSchemeResponder,
) {
    let app = context.app_handle();
    let owner = context.webview_label().to_owned();
    responder.respond(respond_for_label(
        &app.state::<HtmlPreviews>(),
        &owner,
        &request,
    ));
}

pub(crate) fn respond_for_label(
    state: &HtmlPreviews,
    owner: &str,
    request: &Request<Vec<u8>>,
) -> Response<Vec<u8>> {
    let token = match parse_token(&request.uri().to_string()) {
        Some(token) => token,
        None => return plain(404),
    };
    let key = format!("{owner}:{token}");
    if request.method() == "HEAD" {
        let found = match state.state.lock() {
            Ok(previews) => previews
                .entries
                .get(&key)
                .is_some_and(|preview| preview.owner == owner),
            Err(_) => return plain(500),
        };
        return plain(if found { 200 } else { 404 });
    }
    let (html, csp) = match state.state.lock() {
        Ok(mut previews) => match previews.entries.remove(&key) {
            Some(preview) if preview.owner == owner => (preview.html, preview.csp),
            _ => return plain(404),
        },
        Err(_) => return plain(500),
    };
    Response::builder()
        .status(200)
        .header("Content-Type", "text/html; charset=utf-8")
        .header("Content-Security-Policy", csp)
        .header("X-Content-Type-Options", "nosniff")
        .header("Cache-Control", "no-store")
        .header("Referrer-Policy", "no-referrer")
        .body(html)
        .unwrap_or_else(|_| plain(500))
}

fn plain(status: u16) -> Response<Vec<u8>> {
    Response::builder()
        .status(status)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Cache-Control", "no-store")
        .body(Vec::new())
        .expect("static response")
}

fn parse_token(url: &str) -> Option<String> {
    url.split(['/', '?', '#', ':', '.'])
        .find(|segment| is_token(segment))
        .map(|segment| segment.to_ascii_lowercase())
}

fn is_token(candidate: &str) -> bool {
    candidate.len() == 32 && candidate.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn random_token() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| format!("generate preview token: {error}"))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_32_lowercase_hex_and_unique() {
        let first = random_token().unwrap();
        let second = random_token().unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(first, first.to_ascii_lowercase());
        assert_ne!(first, second);
    }

    #[test]
    fn parse_token_accepts_only_our_urls() {
        let token = "0123456789abcdef0123456789abcdef";
        assert_eq!(
            parse_token(&format!("tyller-doc://{token}/preview.html")),
            Some(token.to_string())
        );
        assert_eq!(
            parse_token(&format!(
                "tyller-doc://{}/preview.html",
                token.to_uppercase()
            )),
            Some(token.to_string())
        );
        assert_eq!(
            parse_token(&format!("tyller-doc://{token}")),
            Some(token.to_string())
        );
        assert_eq!(parse_token("asset://localhost/x"), None);
        assert_eq!(parse_token("tyller-doc://short/preview.html"), None);
        assert_eq!(parse_token("tyller-doc://../etc/passwd"), None);
    }

    #[test]
    fn csp_blocks_network_and_frames() {
        assert!(CSP.contains("default-src 'none'"));
        assert!(CSP.contains("connect-src 'none'"));
        assert!(CSP.contains("frame-src 'none'"));
        assert!(CSP.contains("object-src 'none'"));
    }

    #[test]
    fn respond_for_label_serves_own_token_and_rejects_other_owner() {
        let state = HtmlPreviews::default();
        let token = "0123456789abcdef0123456789abcdef";
        let owner = "owner-a";
        {
            let mut previews = state.state.lock().unwrap();
            previews.entries.insert(
                format!("{owner}:{token}"),
                Preview {
                    owner: owner.to_string(),
                    sequence: 1,
                    html: b"<p>hi</p>".to_vec(),
                    csp: CSP,
                },
            );
        }
        let req = Request::builder()
            .uri(format!("tyller-doc://{token}/preview.html"))
            .method("GET")
            .body(Vec::new())
            .unwrap();
        // owner matches
        let resp = respond_for_label(&state, owner, &req);
        assert_eq!(resp.status(), 200);
        // consumed token; re-insert for other owner rejection test
        {
            let mut previews = state.state.lock().unwrap();
            previews.entries.insert(
                format!("{owner}:{token}"),
                Preview {
                    owner: owner.to_string(),
                    sequence: 2,
                    html: b"<p>hi</p>".to_vec(),
                    csp: CSP,
                },
            );
        }
        let resp_other = respond_for_label(&state, "owner-b", &req);
        assert_eq!(resp_other.status(), 404);
    }
}
