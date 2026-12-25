//! The relay webview behind a session, in the running app.

use super::*;

pub struct AppRelayHost(pub tauri::AppHandle);

/// The page every relay loads, read once from the first relay that loaded it.
/// `Webview::url` waits for the GTK main thread, so reading it on every invoke
/// held each keystroke behind any main-thread stall.
static RELAY_URL: OnceLock<tauri::Url> = OnceLock::new();

impl RelayHost for AppRelayHost {
    fn open_relay<'a>(
        &'a self,
        label: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            // Labels are reused per device. A window still under this label
            // belongs to a replaced or expired session: destroy it and wait
            // until it is gone, so the new session never inherits it.
            if let Some(stale) = self.0.get_webview_window(label) {
                let _ = stale.destroy();
                let deadline = Instant::now() + Duration::from_secs(3);
                while self.0.get_webview_window(label).is_some() {
                    if Instant::now() >= deadline {
                        return Err(format!("old {label} did not close"));
                    }
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
            {
                WebviewWindowBuilder::new(
                    &self.0,
                    label,
                    WebviewUrl::App("remote-relay.html".into()),
                )
                .title("Tyller Remote Relay")
                .visible(false)
                .skip_taskbar(true)
                .build()
                .map_err(|e| format!("build {label} failed: {e}"))?;
            }
            let Some(wv) = self.0.get_webview_window(label) else {
                return Err(format!("relay window {label} missing after build"));
            };
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(url) = wv.url() {
                    if url.as_str().contains("remote-relay.html") {
                        let _ = RELAY_URL.set(url);
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    return Err(format!(
                        "timeout waiting for {label} to load remote-relay.html"
                    ));
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            Ok(())
        })
    }

    fn release_relay(&self, label: &str) {
        let app = self.0.clone();
        let service = app.state::<crate::modules::workspace_state::WorkspaceService>();
        service.reset_space_views_of(&app, label);
    }

    fn closes_revoked_shells(&self) -> bool {
        super::super::super::is_headless()
    }

    fn close_device_shells(&self, _device_id: &str) {
        // No shell kill on relay destruction/revocation in Solid: shells are
        // owned by desktop panes; revoke only cancels relay/callback state.
        // `closes_revoked_shells()` stays false for the same reason.
    }

    fn close_relay(&self, label: &str) {
        if let Some(window) = self.0.get_webview_window(label) {
            let _ = window.destroy();
        }
    }

    fn invoke<'a>(
        &'a self,
        label: &'a str,
        cmd: &'a str,
        body: InvokeRequestBody,
        headers: Vec<(String, String)>,
        callback_id: u32,
        error_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
        Box::pin(async move {
            let webview = self
                .0
                .get_webview_window(label)
                .ok_or_else(|| format!("relay window {label} not found"))?;
            let webview = webview.as_ref().clone();
            let url = match RELAY_URL.get() {
                Some(url) => url.clone(),
                None => webview.url().map_err(|e| e.to_string())?,
            };
            let (tx, rx) = oneshot::channel();
            let tx = Mutex::new(Some(tx));
            let invoke_body = match body {
                InvokeRequestBody::Json(v) => InvokeBody::Json(v),
                InvokeRequestBody::Raw(b) => InvokeBody::Raw(b),
            };
            let mut header_map = tauri::http::HeaderMap::new();
            for (k, v) in headers {
                if let (Ok(name), Ok(val)) = (
                    tauri::http::HeaderName::from_bytes(k.as_bytes()),
                    tauri::http::HeaderValue::from_str(&v),
                ) {
                    header_map.insert(name, val);
                }
            }
            let req = InvokeRequest {
                cmd: cmd.to_string(),
                callback: CallbackFn(callback_id),
                error: CallbackFn(error_id),
                url,
                body: invoke_body,
                headers: header_map,
                invoke_key: self.0.invoke_key().to_string(),
            };
            webview.clone().on_message(
                req,
                Box::new(move |_wv, _cmd, response, _cb, _err| {
                    let result = match response {
                        InvokeResponse::Ok(body) => match body {
                            tauri::ipc::InvokeResponseBody::Json(s) => InvokeResult::OkJson(s),
                            tauri::ipc::InvokeResponseBody::Raw(b) => InvokeResult::OkRaw(b),
                        },
                        InvokeResponse::Err(err) => InvokeResult::Err(err.0),
                    };
                    if let Some(sender) = tx.lock().unwrap().take() {
                        let _ = sender.send(result);
                    }
                }),
            );
            tokio::time::timeout(Duration::from_secs(30), rx)
                .await
                .map_err(|_| format!("timeout waiting for {cmd}"))?
                .map_err(|_| format!("responder dropped for {cmd}"))
        })
    }
}
