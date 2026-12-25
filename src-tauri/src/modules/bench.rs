//! Real-application benchmark support ("app lab"). Compiled only with `--features bench`.
//!
//! The scenario driver (`src/bench`, compiled into the frontend only when `TYLLER_BENCH=1`) runs
//! inside the real UI and asks this module for what a page cannot know: the exact WebKit
//! helper process ids that belong to this webview, window state, and native window actions
//! (stepped live resizes, order out/front, miniaturize). Nothing here exists in a normal build.
//!
//! Safety: a bench binary refuses to start under the product identifier, so it can never run
//! against the profile of an installed Tyller. The orchestrator (`scripts/app-lab/run.py`)
//! gives every run its own identifier and `HOME`.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager, WebviewWindow};

/// Identifier of the shipped application; a bench build must not run under it.
const PRODUCT_IDENTIFIER: &str = "io.github.mahdyarief.tyller";

/// Called from `setup` and by every bench command. A bench build must not run under the
/// product identifier (it would share the installed app's profile), and only starts when the
/// orchestrator declared an isolated environment (its own `HOME`, so the control-server
/// descriptor, shell-integration files and history never touch the real user's).
pub fn guard(app: &AppHandle) -> Result<(), String> {
    guard_environment(
        &app.config().identifier,
        std::env::var("TYLLER_BENCH_ISOLATED").ok().as_deref(),
    )
}

fn guard_environment(identifier: &str, isolated: Option<&str>) -> Result<(), String> {
    if identifier == PRODUCT_IDENTIFIER {
        return Err(format!(
            "bench build refuses to run under the product identifier {PRODUCT_IDENTIFIER}; \
             launch it through scripts/app-lab/run.py (isolated identifier and HOME)"
        ));
    }
    if isolated != Some("1") {
        return Err(
            "bench build requires TYLLER_BENCH_ISOLATED=1 (set by scripts/app-lab/run.py together \
             with an isolated HOME)"
                .to_string(),
        );
    }
    Ok(())
}

/// What the orchestrator passed through the environment.
#[derive(Serialize, Debug, PartialEq, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct BenchConfig {
    scenario: Option<Value>,
    report_url: Option<String>,
    identifier: String,
}

fn parse_scenario(raw: Option<&str>) -> Result<Option<Value>, String> {
    match raw.map(str::trim).filter(|value| !value.is_empty()) {
        None => Ok(None),
        Some(text) => serde_json::from_str(text)
            .map(Some)
            .map_err(|error| format!("TYLLER_BENCH_SCENARIO is not valid JSON: {error}")),
    }
}

#[tauri::command]
#[specta::specta]
pub fn bench_config(app: AppHandle) -> Result<BenchConfig, String> {
    guard(&app)?;
    Ok(BenchConfig {
        scenario: parse_scenario(std::env::var("TYLLER_BENCH_SCENARIO").ok().as_deref())?,
        report_url: std::env::var("TYLLER_BENCH_REPORT_URL").ok(),
        identifier: app.config().identifier.clone(),
    })
}

/// A native window action. Sizes are points; resizing keeps the top-left corner fixed.
#[derive(Deserialize, Debug, PartialEq, specta::Type)]
#[serde(tag = "cmd", rename_all = "camelCase")]
pub enum WindowAction {
    Snapshot,
    /// Set the content-area frame size once (no live-resize notifications).
    SetSize {
        width: f64,
        height: f64,
    },
    /// Resize in `count` steps of `(dw, dh)` points like a drag on the bottom-right corner.
    #[serde(rename_all = "camelCase")]
    ResizeSteps {
        dw: f64,
        dh: f64,
        count: u32,
        interval_ms: f64,
        #[serde(default = "yes")]
        live: bool,
        /// Also capture the layer tree in the middle of the drag (see `Layers`).
        #[serde(default)]
        layers_mid: bool,
    },
    Hide {
        #[serde(default = "order_out")]
        mode: String,
    },
    Show {
        #[serde(default = "order_out")]
        mode: String,
    },
    /// Make the window key and the app active (a benchmark needs both).
    Activate,
    /// Wait natively: JavaScript timers are throttled while the window is occluded.
    Sleep {
        ms: f64,
    },
    /// WebKit's own full-GC request for the web processes of this pool.
    Gc,
    /// The web view's Core Animation layer tree in this (UI) process. WebKit mirrors the web
    /// process's composited layers one to one as `CALayer`s here, so counting them (and their
    /// sizes, contents, masks and clips) shows what the page's CSS made composited.
    Layers,
    /// A real key event through the window's `sendEvent:`: the web view's first responder runs
    /// it through the system input context (input sources, dead keys), like a physical key.
    #[serde(rename_all = "camelCase")]
    Key {
        chars: String,
        #[serde(default)]
        chars_ignoring_modifiers: Option<String>,
        key_code: u16,
        /// `NSEventModifierFlags` (shift 1<<17, control 1<<18, option 1<<19, command 1<<20).
        #[serde(default)]
        flags: usize,
        #[serde(default)]
        up: bool,
        #[serde(default)]
        repeat: bool,
    },
    /// The web view's `NSTextInputClient`, the way an input method drives it.
    #[serde(rename_all = "camelCase")]
    Text {
        /// `setMarked`, `insert` or `unmark`.
        op: String,
        #[serde(default)]
        text: String,
    },
}

fn yes() -> bool {
    true
}

fn order_out() -> String {
    "orderout".to_string()
}

#[tauri::command]
#[specta::specta]
pub async fn bench_window(app: AppHandle, action: WindowAction) -> Result<Value, String> {
    guard(&app)?;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "no main window".to_string())?;
    platform::run(app, window, action).await
}

#[tauri::command]
#[specta::specta]
pub fn bench_exit(app: AppHandle) {
    app.exit(0);
}


#[cfg(target_os = "macos")]
mod platform;

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::*;

    pub async fn run(
        _app: AppHandle,
        _window: WebviewWindow,
        _action: WindowAction,
    ) -> Result<Value, String> {
        Err("bench window control is implemented for macOS only".to_string())
    }
}

#[cfg(test)]
mod tests;
