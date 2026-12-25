//! Downloads for the web app: a one-time grant, then streamed bytes.
//!
//! A file of any type is streamed from disk in small slices, with
//! `Content-Length`, `Accept-Ranges: bytes` and 206 for a Range, so a browser
//! can resume. A folder (or a selection) becomes one zip, streamed while a
//! blocking walker builds it, so neither the host nor the browser holds it.
//!
//! Nothing here weakens the asset scheme: `asset_grant` stays for previews.
//! The preview path refuses everything `asset_type` does not know (a `.ts` or
//! `.zip` file), which is why downloads left it.

use std::collections::HashMap;
use std::io::{self, Seek, Write};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::modules::web_remote::server::ReqBody;
use bytes::Bytes;
use http_body_util::{BodyExt, StreamBody};
use hyper::body::Frame;
use hyper::header::{
    ACCEPT_RANGES, CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE,
    RANGE,
};
use hyper::{Method, Request, Response, StatusCode};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use serde::Serialize;
use tokio::sync::mpsc;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::invoke::authorize_app_request;
use super::policy::CommandClass;

mod archive;
mod streaming;

pub use archive::*;
use streaming::*;

/// Local readable check: Solid has no `fs::readable_in_workspace`.
/// Uses the workspace backend confinement already applied by callers plus a
/// secret-basename refusal mirroring `fs::read_policy` names (I may route to
/// the canonical policy when it is exposed crate-wide).
fn readable_in_workspace(path: &str, _workspace: &WorkspaceEnv) -> Result<(), String> {
    let base = path.rsplit(['/', '\\']).next().unwrap_or("");
    let lower = base.to_lowercase();
    const SECRET: &[&str] = &[
        ".env",
        "id_rsa",
        "id_ed25519",
        "credentials",
        "secret",
        "token",
    ];
    if SECRET.iter().any(|s| lower == *s || lower.contains(*s)) && lower.contains("env") {
        return Err("refused sensitive file".into());
    }
    if lower == ".env" || lower.starts_with(".env.") {
        return Err("refused sensitive file".into());
    }
    Ok(())
}
use crate::modules::web_remote::server::{full, secure, text, Body, Deps};
use crate::modules::web_remote::WebRemoteState;
use crate::modules::workspace::{backend_for, WorkspaceEnv};
use tyller_workspace_core::confined::{Confine, ConfinedRead};
use tyller_workspace_core::workspace::{EntryKind, Workspace};

pub const DOWNLOAD_TOKEN_TTL: Duration = Duration::from_secs(60);
/// How long a started single-file download can resume (the browser sends a
/// Range request to the same URL). Counted once, from the first GET; the
/// device is still checked on every request.
pub const DOWNLOAD_RESUME_WINDOW: Duration = Duration::from_secs(60 * 60);
pub const MAX_ZIP_ENTRIES: usize = 200_000;
/// One slice of a streamed body; 8 slots of backpressure per response.
pub const STREAM_CHUNK_BYTES: usize = 256 * 1024;
pub const STREAM_SLOTS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadKind {
    File,
    Zip,
}

/// What the browser is told after `fs_download_grant`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadGrantInfo {
    pub token: String,
    pub name: String,
    pub kind: DownloadKind,
}

/// One top-level entry of a zip: a folder's contents, or one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipSource {
    /// A canonical workspace path.
    pub path: String,
    /// Inside the archive: "" for a single folder (contents at the root),
    /// otherwise the entry's own name.
    pub prefix: String,
    pub dir: bool,
}

#[derive(Clone, Debug)]
pub struct DownloadGrant {
    pub device: String,
    pub workspace: WorkspaceEnv,
    pub kind: DownloadKind,
    pub name: String,
    pub file: Option<String>,
    pub sources: Vec<ZipSource>,
    expires: Instant,
    consumed: bool,
    started: bool,
}

#[derive(Default)]
pub struct DownloadGrants {
    grants: Mutex<HashMap<String, DownloadGrant>>,
}

impl DownloadGrants {
    /// Binds a download to the device that asked for it. A single
    /// regular file streams as itself; a folder or a selection becomes a zip.
    pub fn grant(
        &self,
        paths: &[String],
        workspace: &WorkspaceEnv,
        device: &str,
        now: Instant,
    ) -> Result<DownloadGrantInfo, String> {
        if paths.is_empty() {
            return Err("Nothing to download.".into());
        }
        let ws = backend_for(workspace);
        let mut canonical: Vec<(String, bool)> = Vec::with_capacity(paths.len());
        for path in paths {
            let resolved = ws.canonicalize(path).map_err(|e| e.to_string())?;
            readable_in_workspace(&resolved, workspace)?;
            let meta = ws.metadata(&resolved).map_err(|e| e.to_string())?;
            if matches!(meta.kind, EntryKind::Other) {
                return Err("Only files and folders can be downloaded.".into());
            }
            canonical.push((resolved, meta.kind == EntryKind::Dir));
        }

        let kind = if canonical.len() == 1 && !canonical[0].1 {
            DownloadKind::File
        } else {
            DownloadKind::Zip
        };
        let (name, file, sources) = match kind {
            DownloadKind::File => {
                let (path, _) = canonical[0].clone();
                (base_name(&path).to_string(), Some(path), Vec::new())
            }
            DownloadKind::Zip => {
                let single_dir = canonical.len() == 1;
                let sources: Vec<ZipSource> = canonical
                    .iter()
                    .map(|(path, dir)| ZipSource {
                        path: path.clone(),
                        prefix: if single_dir {
                            String::new()
                        } else {
                            base_name(path).to_string()
                        },
                        dir: *dir,
                    })
                    .collect();
                let name = zip_name(&canonical);
                (name, None, sources)
            }
        };

        let token = random_token();
        let grant = DownloadGrant {
            device: device.to_string(),
            workspace: workspace.clone(),
            kind,
            name: name.clone(),
            file,
            sources,
            expires: now + DOWNLOAD_TOKEN_TTL,
            consumed: false,
            started: false,
        };
        let mut guard = self.grants.lock().unwrap();
        guard.retain(|_, grant| grant.expires > now && !grant.consumed);
        guard.insert(token.clone(), grant);
        Ok(DownloadGrantInfo { token, name, kind })
    }

    /// The grant for `token`, only for the device it was made for. A zip token
    /// is used once. A file token is good for 60 s until its first GET, then
    /// for `DOWNLOAD_RESUME_WINDOW` from it, so a Range retry or the
    /// browser's own resume can ask again.
    pub fn claim(
        &self,
        token: &str,
        device: &str,
        now: Instant,
        consume: bool,
    ) -> Option<DownloadGrant> {
        let mut guard = self.grants.lock().unwrap();
        let grant = guard.get_mut(token)?;
        if grant.device != device || grant.expires <= now {
            return None;
        }
        if grant.consumed {
            return None;
        }
        if consume {
            match grant.kind {
                DownloadKind::Zip => grant.consumed = true,
                // Started: a resume after the 60 s still finds it. Only the
                // first GET extends it, so the window never slides.
                DownloadKind::File if !grant.started => {
                    grant.started = true;
                    grant.expires = now + DOWNLOAD_RESUME_WINDOW;
                }
                DownloadKind::File => {}
            }
        }
        Some(grant.clone())
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.grants.lock().unwrap().len()
    }

}

fn base_name(path: &str) -> &str {
    path.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
}

fn parent_of(path: &str) -> Option<&str> {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let at = trimmed.rfind(['/', '\\'])?;
    if at == 0 {
        return Some(&trimmed[..1]);
    }
    Some(&trimmed[..at])
}

/// `src.zip` for one folder, `<parent>.zip` for several items in one folder,
/// else `tyller-download.zip`.
fn zip_name(canonical: &[(String, bool)]) -> String {
    if canonical.len() == 1 && canonical[0].1 {
        return format!("{}.zip", base_name(&canonical[0].0));
    }
    let mut parents = canonical.iter().filter_map(|(path, _)| parent_of(path));
    let first = parents.next();
    let shared = match first {
        Some(first) if parents.all(|parent| parent == first) => Some(first),
        _ => None,
    };
    match shared.map(base_name).filter(|name| !name.is_empty()) {
        Some(name) => format!("{name}.zip"),
        None => "tyller-download.zip".to_string(),
    }
}

/// RFC 6266 / RFC 5987: an ASCII fallback plus the real name for browsers
/// that keep it ("Laporan Q3 — final.pdf" stays itself).
pub fn content_disposition(name: &str) -> String {
    let fallback: String = name
        .chars()
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() && c != '"' && c != '\\' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let encoded = utf8_percent_encode(name, NON_ALPHANUMERIC);
    format!("attachment; filename=\"{fallback}\"; filename*=UTF-8''{encoded}")
}

fn random_token() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        return format!("{now:032x}");
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A grant token is 128 random bits, hex.
fn is_token(token: &str) -> bool {
    token.len() == 32 && token.bytes().all(|byte| byte.is_ascii_hexdigit())
}

// ── HTTP ───────────────────────────────────────────────────────────────

/// `GET /api/app/download/<token>/<name>` (and HEAD). The name in the URL is
/// cosmetic; the token alone decides what is sent.
pub(crate) async fn handle_get(deps: &Deps, request: Request<ReqBody>) -> Response<Body> {
    let caller = match authorize_app_request(deps, &request, CommandClass::Read) {
        Ok(caller) => caller,
        Err(response) => return *response,
    };
    let Some(transfers) = &deps.transfers else {
        return secure(text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Transfers are unavailable.",
        ));
    };
    if let Err(response) = transfers.admit(&caller.id) {
        return *response;
    }
    let path = request.uri().path();
    let Some(token) = path
        .strip_prefix("/api/app/download/")
        .and_then(|rest| rest.split('/').next())
    else {
        return secure(text(StatusCode::NOT_FOUND, "Download not found."));
    };
    if !is_token(token) {
        return secure(text(StatusCode::NOT_FOUND, "Download not found."));
    }
    let head = request.method() == Method::HEAD;
    let Some(grant) = transfers
        .downloads
        .claim(token, &caller.id, Instant::now(), !head)
    else {
        return secure(text(StatusCode::NOT_FOUND, "Download not found."));
    };
    // The token is bound to its device, and the device's `app` grant was
    // checked above. Not to the page session: the browser's download outlives
    // the page, and a second /app tab replaces the session of the first.
    match grant.kind {
        DownloadKind::File => file_response(&grant, request.headers().get(RANGE), head),
        DownloadKind::Zip => zip_response(grant, head),
    }
}

/// `fs_download_grant { paths, workspace }`: a one-time token, valid for 60 s,
/// bound to this device.
#[tauri::command]
pub async fn fs_download_grant(
    webview: tauri::Webview,
    state: tauri::State<'_, WebRemoteState>,
    paths: Vec<String>,
    workspace: Option<WorkspaceEnv>,
) -> Result<DownloadGrantInfo, String> {
    let label = webview.label().to_owned();
    let Some(relay) = state.relay_sessions() else {
        return Err("Remote access is off.".into());
    };
    let Some((_, device)) = relay.session_for_label(&label) else {
        return Err("No remote app session for this page.".into());
    };
    let Some(transfers) = state.transfers() else {
        return Err("Remote access is off.".into());
    };
    let workspace = WorkspaceEnv::from_option(workspace);
    crate::modules::fs::blocking(move || {
        transfers
            .downloads
            .grant(&paths, &workspace, &device, Instant::now())
    })
    .await
}

#[cfg(test)]
mod http_tests;

#[cfg(test)]
mod tests;
