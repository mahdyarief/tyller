use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tauri::utils::{config::BundleType, platform::bundle_type};
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Update, UpdaterBuilder, UpdaterExt};
use tyller_state::updater::{
    self, CheckResult, ManualUpdateInfo, NativeUpdateInfo, UpdaterSnapshot,
};
use tyller_state::Change;

use super::{palette, state_stream::StateStream};

const TOPIC: &str = "updater";
const GITHUB_LATEST_RELEASE: &str = 
    "https://api.github.com/repos/mahdyarief/tyller/releases/latest";
const MAX_RELEASE_JSON_BYTES: usize = 2 * 1024 * 1024;
const MAX_NOTES_BYTES: usize = 64 * 1024;
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Default)]
struct State {
    snapshot: UpdaterSnapshot,
    native_update: Option<Update>,
}

impl State {
    fn publish(&self, app: &AppHandle) {
        let data =
            serde_json::to_value(&self.snapshot).expect("the updater snapshot has a JSON shape");
        app.state::<StateStream>()
            .publish(TOPIC, Change::Replace(data));
    }
}

#[derive(Default)]
pub struct Updater {
    state: Mutex<State>,
    started: AtomicBool,
}

impl Updater {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Who owns the files of the running program decides what the updater may do.
#[derive(Clone, Copy, Debug, PartialEq)]
enum InstallKind {
    /// An installer or AppImage of ours: the updater replaces it.
    Managed,
    /// A package manager owns the files: show its command.
    Npm,
    Deb,
    Rpm,
    /// Copied by hand (also the headless service): only say that an update exists.
    Copy,
}

fn install_kind(npm: bool, bundle: Option<BundleType>, appimage: bool, exe: &Path) -> InstallKind {
    if npm {
        return InstallKind::Npm;
    }
    match bundle {
        Some(BundleType::Nsis | BundleType::Msi) => InstallKind::Managed,
        Some(BundleType::AppImage) if appimage => InstallKind::Managed,
        // tauri reports App for every macOS program, also one outside a bundle.
        Some(BundleType::App) if exe.to_string_lossy().contains(".app/Contents/MacOS/") => {
            InstallKind::Managed
        }
        Some(BundleType::Deb) => InstallKind::Deb,
        Some(BundleType::Rpm) => InstallKind::Rpm,
        _ => InstallKind::Copy,
    }
}

fn current_install_kind() -> InstallKind {
    install_kind(
        // The npm package's launcher sets this.
        std::env::var_os("TYLLER_INSTALL").is_some_and(|kind| kind == "npm"),
        bundle_type(),
        std::env::var_os("APPIMAGE").is_some(),
        &std::env::current_exe().unwrap_or_default(),
    )
}

fn update_command(kind: InstallKind, version: &str) -> Option<String> {
    let arm = cfg!(target_arch = "aarch64");
    match kind {
        InstallKind::Npm => Some(format!("npm install -g tyller@{version}")),
        InstallKind::Deb => Some(format!(
            "sudo apt install ./Tyller_{version}_{}.deb",
            if arm { "arm64" } else { "amd64" }
        )),
        InstallKind::Rpm => Some(format!(
            "sudo dnf install ./Tyller-{version}-1.{}.rpm",
            if arm { "aarch64" } else { "x86_64" }
        )),
        InstallKind::Managed | InstallKind::Copy => None,
    }
}

pub fn initialize(app: &AppHandle) {
    if let Err(error) = app.plugin(tauri_plugin_updater::Builder::new().build()) {
        log::warn!("could not start the updater: {error}");
    }
    app.state::<Updater>().lock().publish(app);
}

/// Check once after the main window supplies the migrated last-check time.
pub fn start_after_migration(app: &AppHandle, last_check: Option<u64>) {
    if begin_check(app, false, last_check) {
        tauri::async_runtime::spawn(run_check(app.clone()));
    }
}

fn begin_check(app: &AppHandle, manual: bool, last_check: Option<u64>) -> bool {
    let updater = app.state::<Updater>();
    let mut state = updater.lock();
    let prior_last_check = state.snapshot.last_check;
    state.snapshot.last_check = prior_last_check.max(last_check);
    let schedule = manual || !updater.started.swap(true, Ordering::Relaxed);
    let started = schedule && state.snapshot.begin_check(now_ms(), manual);
    if started {
        state.native_update = None;
    }
    if started || state.snapshot.last_check != prior_last_check {
        state.publish(app);
    }
    started
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .try_into()
        .unwrap_or(u64::MAX)
}

enum Release {
    Native(Box<Update>),
    Manual(ManualUpdateInfo),
}

async fn available_release(app: &AppHandle) -> Result<Option<Release>, String> {
    let kind = current_install_kind();
    if kind != InstallKind::Managed {
        return github_release(&app.package_info().version.to_string(), kind)
            .await
            .map(|release| release.map(Release::Manual));
    }
    check_native(app.updater_builder(), CHECK_TIMEOUT)
        .await
        .map(|release| release.map(|update| Release::Native(Box::new(update))))
        .map_err(|error| error.to_string())
}

async fn check_native(
    builder: UpdaterBuilder,
    check_timeout: Duration,
) -> tauri_plugin_updater::Result<Option<Update>> {
    let mut release = builder.timeout(check_timeout).build()?.check().await?;
    if let Some(update) = &mut release {
        update.timeout = Some(DOWNLOAD_TIMEOUT);
    }
    Ok(release)
}

#[derive(serde::Deserialize)]
struct GithubRelease {
    tag_name: String,
    body: Option<String>,
    html_url: String,
}

async fn github_release(
    current: &str,
    kind: InstallKind,
) -> Result<Option<ManualUpdateInfo>, String> {
    // This path bypasses the plugin check that would otherwise install this provider.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let client = reqwest::Client::builder()
        .user_agent(concat!("Tyller/", env!("CARGO_PKG_VERSION")))
        .timeout(CHECK_TIMEOUT)
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(GITHUB_LATEST_RELEASE)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await
        .map_err(|error| error.to_string())?;
    if !response.status().is_success() {
        return Err(format!("GitHub API {}", response.status().as_u16()));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
        if chunk.len() > MAX_RELEASE_JSON_BYTES - bytes.len() {
            return Err("GitHub release response is too large".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    let data =
        serde_json::from_slice::<GithubRelease>(&bytes).map_err(|error| error.to_string())?;
    if !updater::is_newer(&data.tag_name, current) {
        return Ok(None);
    }
    let version = data.tag_name.strip_prefix('v').unwrap_or(&data.tag_name);
    // The UI includes the tag in distro install commands that users can copy.
    if version.len() > 128
        || !version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".+-".contains(&byte))
    {
        return Err("invalid GitHub release version".into());
    }
    let release_url = reqwest::Url::parse(&data.html_url).map_err(|error| error.to_string())?;
    if release_url.scheme() != "https"
        || release_url.host_str() != Some("github.com")
        || release_url.port().is_some()
        || !release_url.username().is_empty()
        || release_url.password().is_some()
        || !release_url
            .path()
            .starts_with("/mahdyarief/tyller/releases/tag/")
    {
        return Err("invalid GitHub release URL".into());
    }
    Ok(Some(ManualUpdateInfo {
        version: version.to_owned(),
        current_version: current.to_owned(),
        body: bounded_notes(data.body.unwrap_or_default()),
        release_url: release_url.into(),
        command: update_command(kind, version),
    }))
}

fn bounded_notes(mut body: String) -> String {
    body.truncate(body.floor_char_boundary(MAX_NOTES_BYTES));
    body
}

async fn run_check(app: AppHandle) {
    let (result, native_update) = match available_release(&app).await {
        Ok(Some(Release::Native(update))) => (
            CheckResult::Available(NativeUpdateInfo {
                version: update.version.clone(),
                body: update.body.clone().map(bounded_notes),
            }),
            Some(*update),
        ),
        Ok(Some(Release::Manual(info))) => (CheckResult::ManualAvailable(info), None),
        Ok(None) => {
            let checked_at = now_ms();
            let history_app = app.clone();
            let result = tauri::async_runtime::spawn_blocking(move || {
                palette::history_store(&history_app)?
                    .set_last_check(checked_at)
                    .map_err(|error| error.to_string())
            })
            .await;
            let result = match result {
                Ok(Ok(())) => CheckResult::Current { checked_at },
                Ok(Err(error)) => {
                    CheckResult::Failed(format!("Could not save the update check time: {error}"))
                }
                Err(error) => {
                    CheckResult::Failed(format!("Could not save the update check time: {error}"))
                }
            };
            (result, None)
        }
        Err(error) => (CheckResult::Failed(error), None),
    };
    let updater = app.state::<Updater>();
    let mut state = updater.lock();
    state.snapshot.finish_check(result);
    state.native_update = native_update;
    state.publish(&app);
}

#[tauri::command]
#[specta::specta]
pub async fn updater_check_now(app: AppHandle) -> Result<(), String> {
    if begin_check(&app, true, None) {
        tauri::async_runtime::spawn(run_check(app));
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn updater_download_and_install(app: AppHandle) -> Result<(), String> {
    let update = {
        let updater = app.state::<Updater>();
        let mut state = updater.lock();
        if !state.snapshot.begin_install() {
            return Ok(());
        }
        let update = state
            .native_update
            .take()
            .expect("native update handle is set when an update is available");
        state.publish(&app);
        update
    };
    tauri::async_runtime::spawn(install(app, update));
    Ok(())
}

async fn install(app: AppHandle, update: Update) {
    let updater = app.state::<Updater>();
    let mut last_progress = None::<Instant>;
    let download = update
        .download(
            |bytes, length| {
                let mut state = updater.lock();
                state.snapshot.download_progress(bytes as u64, length);
                if last_progress.is_none_or(|last| last.elapsed() >= PROGRESS_INTERVAL) {
                    state.publish(&app);
                    last_progress = Some(Instant::now());
                }
            },
            || {
                let mut state = updater.lock();
                state.snapshot.finish_download();
                state.publish(&app);
            },
        )
        .await;
    let result = match download {
        Ok(bytes) => {
            install_on_blocking_pool(move || {
                update.install(bytes).map_err(|error| error.to_string())
            })
            .await
        }
        Err(error) => Err(error.to_string()),
    };
    match result {
        Ok(()) => app.request_restart(),
        Err(error) => {
            let mut state = updater.lock();
            state.snapshot.fail_install(error);
            state.publish(&app);
        }
    }
}

async fn install_on_blocking_pool(
    installer: impl FnOnce() -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(installer)
        .await
        .map_err(|error| format!("Installer task failed: {error}"))?
}

#[tauri::command]
#[specta::specta]
pub async fn updater_dismiss(app: AppHandle) -> Result<(), String> {
    let updater = app.state::<Updater>();
    let mut state = updater.lock();
    if state.snapshot.dismiss() {
        state.native_update = None;
        state.publish(&app);
    }
    Ok(())
}

#[cfg(test)]
#[path = "updater/tests/install.rs"]
mod tests;
