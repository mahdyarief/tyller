#[cfg(any(windows, test))]
pub(crate) mod window;

use tauri::{AppHandle, Emitter, Manager, State};
use tyller_state::settings::{FieldErrors, LspActivation, SettingsPatch};
use tyller_state::settings_store::SettingsStore;
use tyller_state::themes::Theme;

pub(crate) const MIN_WINDOW_SIZE: tauri::LogicalSize<f64> = tauri::LogicalSize::new(820.0, 620.0);

#[tauri::command]
#[specta::specta]
pub async fn settings_update<R: tauri::Runtime>(
    app: AppHandle<R>,
    patch: SettingsPatch,
    durable: Option<bool>,
) -> Result<u64, FieldErrors> {
    let notify = patch
        .0
        .contains_key("autoRemoveWorkerWorktrees")
        .then(|| app.clone());
    let result = if durable == Some(true) {
        tauri::async_runtime::spawn_blocking(move || {
            app.state::<SettingsStore>().update_durable(patch.0)
        })
        .await
        .map_err(|error| FieldErrors::from([("store".into(), error.to_string())]))?
    } else {
        app.state::<SettingsStore>().update(patch.0)
    };
    if let (Some(app), Ok(_)) = (notify, &result) {
        let _ = app.emit("tyller:worktree-setting", ());
    }
    result
}

#[tauri::command]
#[specta::specta]
pub async fn settings_reset(
    state: State<'_, SettingsStore>,
    keys: Vec<String>,
) -> Result<(), FieldErrors> {
    state.reset(&keys)
}

#[tauri::command]
#[specta::specta]
pub async fn settings_set_lsp_activation(
    state: State<'_, SettingsStore>,
    id: String,
    value: Option<LspActivation>,
) -> Result<(), FieldErrors> {
    state.set_lsp_activation(id, value)
}

#[tauri::command]
#[specta::specta]
pub async fn themes_custom_save(
    app: AppHandle,
    theme: Theme,
    durable: Option<bool>,
) -> Result<(), String> {
    if durable == Some(true) {
        tauri::async_runtime::spawn_blocking(move || {
            app.state::<SettingsStore>().save_theme_durable(theme)
        })
        .await
        .map_err(|error| error.to_string())?
    } else {
        app.state::<SettingsStore>().save_theme(theme)
    }
}

#[tauri::command]
#[specta::specta]
pub async fn themes_custom_get(app: AppHandle, id: String) -> Option<Theme> {
    app.state::<SettingsStore>().custom_theme(&id)
}

#[tauri::command]
#[specta::specta]
pub async fn themes_custom_delete(
    state: State<'_, SettingsStore>,
    id: String,
) -> Result<(), String> {
    state.delete_theme(&id)
}

#[cfg(test)]
#[path = "settings/tests/ipc.rs"]
mod tests;
