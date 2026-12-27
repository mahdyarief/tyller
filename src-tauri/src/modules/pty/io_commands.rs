use super::control::Client;
use super::*;
use portable_pty::PtySize;

/// Types into a shell this process opened (the agent launch from /app/).
pub(crate) async fn write_session(state: &PtyState, id: u32, bytes: Vec<u8>) -> Result<(), String> {
    let session = state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "no session".to_string())?;
    session.write(bytes).await
}

// Input is the latency-critical path: raw body + id header skips JSON
// serialization of every keystroke on both sides of the IPC boundary.
#[tauri::command]
pub async fn pty_write(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let id: u32 = request
        .headers()
        .get("x-pty-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| "pty_write: missing x-pty-id header".to_string())?;
    let tauri::ipc::InvokeBody::Raw(bytes) = request.body() else {
        return Err("pty_write: expected raw body".to_string());
    };
    let session = state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| {
            log::warn!("pty_write: unknown id={id}");
            "no session".to_string()
        })?;
    if !can_present(&state, &session, webview.label(), id) {
        return Err("session belongs to another document".into());
    }
    if state.views.view_count(id) > 0 && !state.views.has_view(webview.label(), id) {
        return Err("detached view cannot send input".into());
    }
    let control = state.control(id, &session);
    let mut lease = control.lock().await;
    let confirm = request
        .headers()
        .get("x-tyller-take")
        .and_then(|v| v.to_str().ok());
    lease.input(
        Client::Desktop(webview.label().into()),
        confirm,
        std::time::Instant::now(),
    )?;
    // One ordered queue per session feeds a dedicated writer thread: no task
    // spawn or lock per keystroke, and the result is the real pipe write's.
    session.write(bytes.clone()).await.map_err(|e| {
        log::debug!("pty_write id={id} failed: {e}");
        e
    })
}

#[tauri::command]
#[specta::specta]
pub async fn pty_resize(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    id: u32,
    cols: u16,
    rows: u16,
    pixel_width: Option<u16>,
    pixel_height: Option<u16>,
) -> Result<(), String> {
    let session = state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "no session".to_string())?;
    if !can_present(&state, &session, webview.label(), id) {
        return Err("session belongs to another document".into());
    }
    let lease = state.control(id, &session).lock_owned().await;
    match lease.status(&Client::Desktop(webview.label().into())) {
        "mine" => {}
        "other" => {
            use tauri::Emitter;
            if let Some((cols, rows)) = session.size_now() {
                let _ = webview.emit_to(webview.label(), "tyller:pty-taken", (id, cols, rows));
            }
            return Ok(());
        }
        _ => return Ok(()),
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _lease = lease;
        session
            .resize(PtySize {
                rows,
                cols,
                pixel_width: pixel_width.unwrap_or(0),
                pixel_height: pixel_height.unwrap_or(0),
            })
            .map_err(|e| {
                log::warn!("pty_resize id={id} failed: {e}");
                e
            })
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Pushes the terminal's theme so colour queries (`OSC 4/10/11/12`,
/// `CSI ? 996 n`) are answered by the reader without a webview round trip.
#[tauri::command]
#[specta::specta]
pub async fn pty_set_colors(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    id: u32,
    colors: TerminalColors,
) -> Result<(), String> {
    if !shows_terminals(webview.label()) {
        return Ok(());
    }
    let session = state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .cloned()
        .ok_or_else(|| "no session".to_string())?;
    let headless = crate::modules::web_remote::is_headless();
    if !takes_colors(webview.label(), headless, session.colors_now().is_some()) {
        return Ok(());
    }
    if shows_terminals(webview.label()) && (headless || !webview.label().starts_with("remote-")) {
        *state.last_colors.lock().unwrap() = Some(colors);
    }
    tauri::async_runtime::spawn_blocking(move || session.set_colors(colors))
        .await
        .map_err(|error| error.to_string())?
}

/// Nobody sees the windows of a headless host, and their theme (light, without
/// a desktop to follow) is not the one its browsers draw with.
pub(super) fn shows_terminals(label: &str) -> bool {
    label.starts_with("remote-") || !crate::modules::web_remote::is_headless()
}

// a browser's theme must not repaint what the desktop shows
pub(super) fn takes_colors(label: &str, headless: bool, known: bool) -> bool {
    if label.starts_with("remote-") {
        headless || !known
    } else {
        !headless
    }
}

pub(super) fn can_present(state: &PtyState, session: &Session, label: &str, id: u32) -> bool {
    session.owner.as_ref() == label
        || (session.owner.as_ref() == "main"
            && label.starts_with("space-")
            && state.views.has_view(label, id))
}

#[cfg(feature = "native-vt")]
fn owned_session(state: &PtyState, owner: &str, id: u32) -> Result<Arc<Session>, String> {
    state
        .sessions
        .read()
        .unwrap()
        .get(&id)
        .filter(|session| can_present(state, session, owner, id))
        .cloned()
        .ok_or_else(|| "no session".to_string())
}

#[tauri::command]
#[specta::specta]
pub async fn pty_native_tick(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    ids: Vec<u32>,
    refresh: Vec<u32>,
) -> Result<(), String> {
    check_presentation_batch(&ids)?;
    check_presentation_batch(&refresh)?;
    #[cfg(feature = "native-vt")]
    {
        let mut requested = std::collections::BTreeMap::new();
        requested.extend(ids.into_iter().map(|id| (id, false)));
        requested.extend(refresh.into_iter().map(|id| (id, true)));
        let targets: Vec<_> = {
            let sessions = state.sessions.read().unwrap();
            requested
                .into_iter()
                .filter_map(|(id, refresh)| {
                    let session = sessions
                        .get(&id)
                        .filter(|session| can_present(&state, session, webview.label(), id))?;
                    Some((session.clone(), refresh))
                })
                .collect()
        };
        tauri::async_runtime::spawn_blocking(move || {
            for (session, refresh) in targets {
                session.native_tick(refresh);
            }
        })
        .await
        .map_err(|error| error.to_string())
    }
    #[cfg(not(feature = "native-vt"))]
    {
        let _ = (webview, state);
        Err("Native terminal support is unavailable in this build".into())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn pty_native_intent(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    id: u32,
    intent: native::NativeIntent,
) -> Result<Option<String>, String> {
    #[cfg(feature = "native-vt")]
    {
        let session = owned_session(&state, webview.label(), id)?;
        tauri::async_runtime::spawn_blocking(move || session.native_intent(intent))
            .await
            .map_err(|error| error.to_string())?
    }
    #[cfg(not(feature = "native-vt"))]
    {
        let _ = (webview, state, id, intent);
        Err("Native terminal support is unavailable in this build".into())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn pty_native_input(
    webview: tauri::Webview,
    state: tauri::State<'_, PtyState>,
    id: u32,
    input: native_input::NativeInput,
    takeover: Option<String>,
) -> Result<(), String> {
    #[cfg(feature = "native-vt")]
    {
        use native_input::NativeInput;
        let session = owned_session(&state, webview.label(), id)?;
        let control = state.control(id, &session);
        let mut lease = control.lock().await;
        let client = Client::Desktop(webview.label().into());
        if matches!(
            input,
            NativeInput::Focus { .. }
                | NativeInput::Key { action: 0, .. }
                | NativeInput::Mouse { .. }
                | NativeInput::Arrows { .. }
        ) {
            if lease.status(&client) != "mine" {
                return Ok(());
            }
        } else {
            lease.input(client, takeover.as_deref(), std::time::Instant::now())?;
        }
        session.write_native(input).await
    }
    #[cfg(not(feature = "native-vt"))]
    {
        let _ = (webview, state, id, input, takeover);
        Err("Native terminal support is unavailable in this build".into())
    }
}
