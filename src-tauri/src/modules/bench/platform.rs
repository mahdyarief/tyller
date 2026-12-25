use super::*;
use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::{NSPoint, NSRange, NSRect, NSString};
use std::time::{Duration, Instant};

/// Sends a message with an optional `sender` argument (`orderOut:` and friends).
macro_rules! send_sender {
    ($target:expr, $selector:ident) => {
        unsafe {
            let _: () = msg_send![$target, $selector: None::<&AnyObject>];
        }
    };
}

/// Sends a message that takes no argument.
macro_rules! send_plain {
    ($target:expr, $selector:ident) => {
        unsafe {
            let _: () = msg_send![$target, $selector];
        }
    };
}

mod inspect;
use inspect::{layers, snapshot};

/// `NSWindowOcclusionStateVisible`.
const OCCLUSION_VISIBLE: usize = 1 << 1;
const MIN_WIDTH: f64 = 480.0;
const MIN_HEIGHT: f64 = 320.0;

pub async fn run(
    app: AppHandle,
    window: WebviewWindow,
    action: WindowAction,
) -> Result<Value, String> {
    match action {
        WindowAction::Snapshot => snapshot(&window).await,
        WindowAction::SetSize { width, height } => {
            main(&app, move |app| set_size(app, width, height, false)).await?;
            snapshot(&window).await
        }
        WindowAction::ResizeSteps {
            dw,
            dh,
            count,
            interval_ms,
            live,
            layers_mid,
        } => {
            let started = Instant::now();
            let mut mid = Value::Null;
            let live_state = if live {
                live_resize(&window, true).await?
            } else {
                Value::Null
            };
            for step in 0..count {
                if layers_mid && step == count / 2 {
                    mid = layers(&window).await?;
                }
                tokio::time::sleep(Duration::from_secs_f64(interval_ms.max(0.0) / 1000.0))
                    .await;
                main(&app, move |app| {
                    let (width, height) = content_size(app);
                    set_size(app, width + dw, height + dh, true);
                })
                .await?;
            }
            let live_end = if live {
                live_resize(&window, false).await?
            } else {
                Value::Null
            };
            Ok(json!({
                "ok": true,
                "steps": count,
                "ms": started.elapsed().as_secs_f64() * 1000.0,
                "live": live_state,
                "liveEnd": live_end,
                "layersMid": mid,
            }))
        }
        WindowAction::Hide { mode } => {
            if !matches!(mode.as_str(), "orderout" | "miniaturize") {
                return Ok(json!({"ok": false, "error": format!("unknown mode {mode}")}));
            }
            let hide_mode = mode.clone();
            main(&app, move |app| {
                let window = ns_window(app);
                match hide_mode.as_str() {
                    "miniaturize" => send_sender!(window, miniaturize),
                    _ => send_sender!(window, orderOut),
                }
            })
            .await?;
            let (ok, ms) = wait_until(&app, is_occluded).await;
            let occluded = main(&app, is_occluded).await?;
            Ok(json!({"ok": ok, "occluded": occluded, "ms": ms, "mode": mode}))
        }
        WindowAction::Show { mode } => {
            let show_mode = mode.clone();
            main(&app, move |app| {
                let window = ns_window(app);
                if show_mode == "miniaturize" {
                    send_sender!(window, deminiaturize);
                } else {
                    send_sender!(window, makeKeyAndOrderFront);
                }
                activate_app();
            })
            .await?;
            let (ok, ms) = wait_until(&app, |app| {
                let ready = !is_occluded(app) && is_key(app) && app_active();
                if !ready {
                    // Another application may hold activation briefly; keep asking.
                    send_sender!(ns_window(app), makeKeyAndOrderFront);
                    activate_app();
                }
                ready
            })
            .await;
            let state = main(&app, |app| {
                json!({"visible": !is_occluded(app), "key": is_key(app), "active": app_active()})
            })
            .await?;
            Ok(json!({"ok": ok, "ms": ms, "mode": mode, "state": state}))
        }
        WindowAction::Activate => {
            main(&app, |app| {
                send_sender!(ns_window(app), makeKeyAndOrderFront);
                activate_app();
            })
            .await?;
            let (ok, ms) =
                wait_until(&app, |app| !is_occluded(app) && is_key(app) && app_active()).await;
            Ok(json!({"ok": ok, "ms": ms}))
        }
        WindowAction::Sleep { ms } => {
            tokio::time::sleep(Duration::from_secs_f64(ms.max(0.0) / 1000.0)).await;
            Ok(json!({"ok": true}))
        }
        WindowAction::Gc => gc(&window).await,
        WindowAction::Layers => layers(&window).await,
        WindowAction::Key {
            chars,
            chars_ignoring_modifiers,
            key_code,
            flags,
            up,
            repeat,
        } => {
            main(&app, move |app| {
                send_key(
                    app,
                    &chars,
                    chars_ignoring_modifiers.as_deref().unwrap_or(&chars),
                    key_code,
                    flags,
                    up,
                    repeat,
                )
            })
            .await
        }
        WindowAction::Text { op, text } => text_input(&window, op, text).await,
    }
}

fn send_key(
    app: &AppHandle,
    chars: &str,
    chars_ignoring_modifiers: &str,
    key_code: u16,
    flags: usize,
    up: bool,
    repeat: bool,
) -> Value {
    const KEY_DOWN: usize = 10;
    const KEY_UP: usize = 11;
    let class = AnyClass::get(c"NSEvent").expect("AppKit is loaded");
    let chars = NSString::from_str(chars);
    let ignoring = NSString::from_str(chars_ignoring_modifiers);
    let window = ns_window(app);
    let process_info: Retained<AnyObject> = unsafe {
        msg_send![
            AnyClass::get(c"NSProcessInfo").expect("Foundation is loaded"),
            processInfo
        ]
    };
    let uptime: f64 = unsafe { msg_send![&*process_info, systemUptime] };
    let number: isize = unsafe { msg_send![window, windowNumber] };
    let event: Option<Retained<AnyObject>> = unsafe {
        msg_send![
            class,
            keyEventWithType: if up { KEY_UP } else { KEY_DOWN },
            location: NSPoint::new(0.0, 0.0),
            modifierFlags: flags,
            timestamp: uptime,
            windowNumber: number,
            context: None::<&AnyObject>,
            characters: &*chars,
            charactersIgnoringModifiers: &*ignoring,
            isARepeat: repeat,
            keyCode: key_code
        ]
    };
    let Some(event) = event else {
        return json!({"ok": false, "error": "no event"});
    };
    unsafe {
        let _: () = msg_send![window, sendEvent: &*event];
    }
    json!({"ok": true})
}

async fn text_input(window: &WebviewWindow, op: String, text: String) -> Result<Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |platform| {
            let web = unsafe { &*platform.inner().cast::<AnyObject>() };
            let none = NSRange::new(usize::MAX >> 1, 0);
            let string = NSString::from_str(&text);
            let ok = match op.as_str() {
                "setMarked" => {
                    let selected = NSRange::new(text.encode_utf16().count(), 0);
                    unsafe {
                        let _: () = msg_send![web, setMarkedText: &*string, selectedRange: selected, replacementRange: none];
                    }
                    true
                }
                "insert" => {
                    unsafe {
                        let _: () = msg_send![web, insertText: &*string, replacementRange: none];
                    }
                    true
                }
                "unmark" => {
                    send_plain!(web, unmarkText);
                    true
                }
                _ => false,
            };
            let _ = tx.send(json!({"ok": ok}));
        })
        .map_err(|error| format!("with_webview: {error}"))?;
    rx.await.map_err(|error| format!("text: {error}"))
}

/// Runs `work` on the main thread with the app handle and returns its result.
async fn main<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce(&AppHandle) -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(work(&handle));
    })
    .map_err(|error| format!("main thread dispatch: {error}"))?;
    rx.await.map_err(|error| format!("main thread: {error}"))
}

async fn wait_until(
    app: &AppHandle,
    condition: impl FnMut(&AppHandle) -> bool + Clone + Send + 'static,
) -> (bool, f64) {
    let started = Instant::now();
    loop {
        let check = condition.clone();
        let met = main(app, move |app| {
            let mut check = check;
            check(app)
        })
        .await
        .unwrap_or(false);
        let elapsed = started.elapsed();
        if met {
            return (true, elapsed.as_secs_f64() * 1000.0);
        }
        if elapsed > Duration::from_secs(4) {
            return (false, elapsed.as_secs_f64() * 1000.0);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn ns_window(app: &AppHandle) -> &'static AnyObject {
    let window = app
        .get_webview_window("main")
        .expect("main window exists while the bench runs");
    let pointer = window.ns_window().expect("main window has an NSWindow");
    // Tauri owns the NSWindow for the life of the process; callers run on the main thread.
    unsafe { &*pointer.cast::<AnyObject>() }
}

fn is_occluded(app: &AppHandle) -> bool {
    let state: usize = unsafe { msg_send![ns_window(app), occlusionState] };
    state & OCCLUSION_VISIBLE == 0
}

fn is_key(app: &AppHandle) -> bool {
    unsafe { msg_send![ns_window(app), isKeyWindow] }
}

fn shared_application() -> Retained<AnyObject> {
    let class = AnyClass::get(c"NSApplication").expect("AppKit is loaded");
    unsafe { msg_send![class, sharedApplication] }
}

fn app_active() -> bool {
    unsafe { msg_send![&*shared_application(), isActive] }
}

fn activate_app() {
    unsafe {
        let _: () = msg_send![&*shared_application(), activateIgnoringOtherApps: true];
    }
}

fn frame(app: &AppHandle) -> NSRect {
    unsafe { msg_send![ns_window(app), frame] }
}

/// Window frame size in points (what `resizeSteps` in the renderer lab steps).
fn content_size(app: &AppHandle) -> (f64, f64) {
    let frame = frame(app);
    (frame.size.width, frame.size.height)
}

fn set_size(app: &AppHandle, width: f64, height: f64, display: bool) {
    let mut next = frame(app);
    let top = next.origin.y + next.size.height;
    next.size.width = width.max(MIN_WIDTH);
    next.size.height = height.max(MIN_HEIGHT);
    next.origin.y = top - next.size.height;
    unsafe {
        let _: () = msg_send![ns_window(app), setFrame: next, display: display];
    }
}

/// Mimics what AppKit sends while the user drags a window edge: the content view is told and
/// forwards to its subviews; the web view (reached through wry, not by class name) is told
/// directly when that did not arrive. Reports whether it ended up in live resize.
async fn live_resize(window: &WebviewWindow, begin: bool) -> Result<Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let app = window.app_handle().clone();
    window
        .with_webview(move |platform| {
            let web = unsafe { &*platform.inner().cast::<AnyObject>() };
            let content: Option<Retained<AnyObject>> =
                unsafe { msg_send![ns_window(&app), contentView] };
            let state = if begin {
                if let Some(content) = &content {
                    send_plain!(&**content, viewWillStartLiveResize);
                }
                send_plain!(web, viewWillStartLiveResize);
                // `inLiveResize` stays false: only AppKit's own window drag sets it. The
                // notification is what WKWebView acts on (it switches to synchronous resizes).
                json!({"notified": true, "webViewClass": web.class().name().to_string_lossy()})
            } else {
                send_plain!(web, viewDidEndLiveResize);
                if let Some(content) = &content {
                    send_plain!(&**content, viewDidEndLiveResize);
                }
                json!({"notified": true})
            };
            let _ = tx.send(state);
        })
        .map_err(|error| format!("with_webview: {error}"))?;
    rx.await.map_err(|error| format!("live resize: {error}"))
}

pub(super) async fn gc(window: &WebviewWindow) -> Result<Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |platform| {
            let web = unsafe { &*platform.inner().cast::<AnyObject>() };
            let configuration: Retained<AnyObject> = unsafe { msg_send![web, configuration] };
            let pool: Retained<AnyObject> = unsafe { msg_send![&*configuration, processPool] };
            let responds: bool = unsafe {
                msg_send![&*pool, respondsToSelector: objc2::sel!(_garbageCollectJavaScriptObjectsForTesting)]
            };
            if responds {
                send_plain!(&*pool, _garbageCollectJavaScriptObjectsForTesting);
            }
            let _ = tx.send(json!({"ok": responds}));
        })
        .map_err(|error| format!("with_webview: {error}"))?;
    rx.await.map_err(|error| format!("gc: {error}"))
}
