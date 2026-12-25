use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};

use tauri::{AppHandle, Emitter, EventTarget, Manager};
use tauri_plugin_notification::NotificationExt;
use tyller_state::agents::policy::{
    NotificationDelivery, NotificationEffect, NotificationSettings, NotificationState,
};
use tyller_state::settings_store::SettingsStore;

const EFFECT_EVENT: &str = "tyller:agent-notification-effect";

pub(super) fn settings<R: tauri::Runtime>(app: &AppHandle<R>) -> NotificationSettings {
    app.state::<SettingsStore>()
        .read_settings(|settings| NotificationSettings {
            enabled: settings.agent_notifications,
            sound: settings.agent_notification_sound,
        })
}

pub(super) fn deliver(app: &AppHandle, owner: &str, effect: NotificationEffect) {
    match effect.delivery {
        NotificationDelivery::Bell => return,
        NotificationDelivery::Toast => {}
        NotificationDelivery::Native => {
            // Desktop returns after preparing a request, before the OS displays it.
            let requested = app
                .notification()
                .builder()
                .title(&effect.notification.title)
                .body(effect.native_body())
                .show();
            if let Err(error) = requested {
                log::warn!("Agent notification request failed: {error}");
                return;
            }
            if !effect.play_sound(true) {
                return;
            }
        }
    }
    let _ = app.emit_to(EventTarget::webview_window(owner), EFFECT_EVENT, effect);
}

/// Durable pane id to its tab and leaf in this run.
pub(super) type Panes = BTreeMap<String, (u32, u32)>;

pub(super) fn path(app: &AppHandle) -> Option<PathBuf> {
    app.path()
        .app_data_dir()
        .ok()
        .map(|dir| dir.join("agent-notifications.json"))
}

pub(super) fn load(path: &Path, now: u64, panes: &Panes) -> io::Result<NotificationState> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Default::default()),
        Err(error) => return Err(error),
    };
    let mut state: NotificationState = serde_json::from_reader(BufReader::new(file))?;
    if state.restore(now, panes) {
        if let Err(error) = save(path, &state) {
            log::warn!("Could not prune saved agent notifications: {error}");
        }
    }
    Ok(state)
}

pub(super) fn save(path: &Path, state: &NotificationState) -> io::Result<()> {
    let Some(parent) = path.parent() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "bell state needs a parent folder",
        ));
    };
    fs::create_dir_all(parent)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    let mut writer = BufWriter::new(temp.as_file_mut());
    serde_json::to_writer(&mut writer, state)?;
    writer.flush()?;
    drop(writer);
    temp.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tyller_state::agents::policy::{NotificationFocus, NotificationIntent, NotificationKind};

    #[test]
    fn bell_file_survives_multiple_atomic_replacements_and_loads_an_old_empty_state() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agent-notifications.json");
        fs::write(&path, "{}").unwrap();
        let panes = Panes::from([("pane_1".into(), (2, 3))]);
        let mut bell = load(&path, 100, &panes).unwrap();
        assert!(bell.history().is_empty());
        let line = bell
            .route(
                NotificationIntent::terminal("codex", NotificationKind::Finished, Some(2), 3, None),
                NotificationFocus::default(),
                NotificationSettings::default(),
                100,
            )
            .unwrap()
            .notification;
        bell.note_panes(&panes);
        assert!(bell.mute_agent("claude", true));
        save(&path, &bell).unwrap();
        let mut after = load(&path, 101, &panes).unwrap();
        assert_eq!(after.history()[0], line);
        assert!(after.muted_agents().contains("claude"));
        assert!(after.mark_read(|_| true));
        save(&path, &after).unwrap();
        assert!(load(&path, 102, &panes).unwrap().history()[0].read);

        let next_month = 100 + 30 * 24 * 60 * 60 * 1_000;
        assert!(load(&path, next_month, &panes)
            .unwrap()
            .history()
            .is_empty());
        // Expired lines are removed from the persisted file as well.
        assert!(load(&path, 100, &panes).unwrap().history().is_empty());
    }
}
