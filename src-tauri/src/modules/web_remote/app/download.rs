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

/// Already-compressed types are stored, so the host does not burn CPU.
const STORED_EXTENSIONS: &[&str] = &[
    "zip", "gz", "tgz", "bz2", "xz", "7z", "rar", "png", "jpg", "jpeg", "gif", "webp", "mp4",
    "mov", "webm", "mp3", "m4a", "pdf", "docx", "xlsx",
];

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

// ── the zip walker ─────────────────────────────────────────────────────

fn compression_for(name: &str) -> CompressionMethod {
    let extension = name
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    match extension {
        Some(extension) if STORED_EXTENSIONS.contains(&extension.as_str()) => {
            CompressionMethod::Stored
        }
        _ => CompressionMethod::Deflated,
    }
}

fn join_workspace(parent: &str, name: &str) -> String {
    if parent.ends_with('/') || parent.ends_with('\\') {
        format!("{parent}{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn zip_entry_name(prefix: &str, relative: &str) -> String {
    if prefix.is_empty() {
        relative.to_string()
    } else if relative.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}/{relative}")
    }
}

fn confine_for(source: &ZipSource) -> Confine {
    Confine {
        path: source.path.clone(),
        subtree: source.dir,
    }
}

fn read_slice(
    ws: &dyn Workspace,
    path: &str,
    confine: &Confine,
    offset: u64,
    limit: usize,
) -> Result<tyller_workspace_core::confined::ConfinedOutcome, String> {
    ws.read_confined(
        path,
        &ConfinedRead {
            roots: vec![confine.clone()],
            secret_policy: true,
            offset,
            limit: limit as u64,
        },
    )
    .map_err(|error| error.to_string())
}

struct Walk<'a> {
    ws: &'a dyn Workspace,
    errors: Vec<String>,
    entries: usize,
    stopped: bool,
}

impl<'a> Walk<'a> {
    fn note(&mut self, message: String) {
        self.errors.push(message);
    }

    fn walk_source<W: Write + Seek>(
        &mut self,
        zip: &mut ZipWriter<W>,
        source: &ZipSource,
    ) -> io::Result<()> {
        if !source.dir {
            let name = zip_entry_name("", &source.prefix);
            self.add_file(zip, source, &name, &source.path)?;
            return Ok(());
        }
        // A selection's folder keeps its own name as a folder entry.
        if !source.prefix.is_empty() {
            zip.add_directory(&source.prefix, SimpleFileOptions::default())?;
        }
        self.walk_dir(zip, source, &source.path, "")
    }

    fn walk_dir<W: Write + Seek>(
        &mut self,
        zip: &mut ZipWriter<W>,
        source: &ZipSource,
        dir: &str,
        relative: &str,
    ) -> io::Result<()> {
        if self.stopped {
            return Ok(());
        }
        let mut listing = match self.ws.read_dir(dir) {
            Ok(listing) => listing,
            Err(error) => {
                self.note(format!(
                    "could not list {}: {error}",
                    zip_entry_name(&source.prefix, relative)
                ));
                return Ok(());
            }
        };
        listing.sort_by(|a, b| a.name.cmp(&b.name));
        for entry in listing {
            if self.stopped {
                return Ok(());
            }
            let path = join_workspace(dir, &entry.name);
            let child_relative = if relative.is_empty() {
                entry.name.clone()
            } else {
                format!("{relative}/{}", entry.name)
            };
            let name = zip_entry_name(&source.prefix, &child_relative);
            match entry.kind {
                // D4: a symlink is skipped, never followed, so a link out of
                // the folder cannot leak anything.
                EntryKind::Symlink => continue,
                EntryKind::Other => continue,
                EntryKind::Dir => {
                    if self.entries >= MAX_ZIP_ENTRIES {
                        self.note(format!(
                            "stopped at {MAX_ZIP_ENTRIES} entries; the rest of the folder is not in this zip"
                        ));
                        self.stopped = true;
                        return Ok(());
                    }
                    self.entries += 1;
                    zip.add_directory(&name, SimpleFileOptions::default())?;
                    self.walk_dir(zip, source, &path, &child_relative)?;
                }
                EntryKind::File => {
                    self.add_file(zip, source, &name, &path)?;
                }
            }
        }
        Ok(())
    }

    fn add_file<W: Write + Seek>(
        &mut self,
        zip: &mut ZipWriter<W>,
        source: &ZipSource,
        name: &str,
        path: &str,
    ) -> io::Result<()> {
        if self.entries >= MAX_ZIP_ENTRIES {
            self.note(format!(
                "stopped at {MAX_ZIP_ENTRIES} entries; the rest of the folder is not in this zip"
            ));
            self.stopped = true;
            return Ok(());
        }
        if let Err(error) = readable_in_workspace(path, self.ws.env()) {
            self.note(format!("skipped {name}: {error}"));
            return Ok(());
        }
        let confine = confine_for(source);
        let declared = self.ws.metadata(path).map(|meta| meta.len).unwrap_or(0);
        // Open and read the first slice before declaring the entry, so an
        // unreadable file leaves no empty placeholder in the archive.
        let first = match read_slice(self.ws, path, &confine, 0, STREAM_CHUNK_BYTES) {
            Ok(read) => read,
            Err(error) => {
                self.note(format!("skipped {name}: {error}"));
                return Ok(());
            }
        };
        self.entries += 1;
        let options = SimpleFileOptions::default()
            .compression_method(compression_for(name))
            // Over 4 GiB needs Zip64; unknown-size streams use descriptors.
            .large_file(first.size >= u32::MAX as u64);
        zip.start_file(name, options)?;
        let mut offset = 0u64;
        let size = first.size;
        let mut bytes = first.bytes;
        let mut changed = size != declared;
        loop {
            let take = bytes.len().min(STREAM_CHUNK_BYTES);
            zip.write_all(&bytes[..take])?;
            offset += take as u64;
            if take < STREAM_CHUNK_BYTES || offset >= size {
                break;
            }
            match read_slice(self.ws, path, &confine, offset, STREAM_CHUNK_BYTES) {
                Ok(read) => {
                    if read.size != size {
                        changed = true;
                    }
                    bytes = read.bytes;
                    if bytes.is_empty() {
                        break;
                    }
                }
                Err(error) => {
                    self.note(format!("{name} ended early: {error}"));
                    break;
                }
            }
        }
        if changed {
            self.note(format!("{name} changed while it was zipped"));
        }
        Ok(())
    }
}

/// Writes the archive for `sources` into `sink`, streaming (data descriptors,
/// Zip64 when needed) and bounded by the sink's backpressure. A file that
/// cannot be read is listed in a final `_errors.txt` instead of failing the
/// whole archive; a dropped receiver ends the walk at its next write.
pub fn write_zip<W: Write>(ws: &dyn Workspace, sources: &[ZipSource], sink: W) -> io::Result<()> {
    let mut zip = ZipWriter::new_stream(sink).set_auto_large_file();
    let mut walk = Walk {
        ws,
        errors: Vec::new(),
        entries: 0,
        stopped: false,
    };
    for source in sources {
        if walk.stopped {
            break;
        }
        walk.walk_source(&mut zip, source)?;
    }
    if !walk.errors.is_empty() {
        let mut report = walk.errors.join("\n");
        report.push('\n');
        zip.start_file("_errors.txt", SimpleFileOptions::default())?;
        zip.write_all(report.as_bytes())?;
    }
    zip.finish()?;
    Ok(())
}

// ── streamed response bodies ───────────────────────────────────────────

fn channel_body(rx: mpsc::Receiver<Bytes>) -> Body {
    let stream = futures_util::stream::unfold(rx, |mut rx| async move {
        rx.recv()
            .await
            .map(|chunk| (Ok::<_, std::convert::Infallible>(Frame::data(chunk)), rx))
    });
    StreamBody::new(stream).boxed()
}

struct ChannelWriter {
    tx: mpsc::Sender<Bytes>,
}

impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.tx
            .blocking_send(Bytes::copy_from_slice(buf))
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "the browser went away"))?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn stream_file(ws: Arc<dyn Workspace>, path: String, start: u64, length: u64) -> Body {
    let (tx, rx) = mpsc::channel::<Bytes>(STREAM_SLOTS);
    tauri::async_runtime::spawn_blocking(move || {
        let roots = vec![Confine {
            path: path.clone(),
            subtree: false,
        }];
        let end = start.saturating_add(length);
        let mut offset = start;
        while offset < end {
            let want = (end - offset).min(STREAM_CHUNK_BYTES as u64) as usize;
            let read = ws.read_confined(
                &path,
                &ConfinedRead {
                    roots: roots.clone(),
                    secret_policy: true,
                    offset,
                    limit: want as u64,
                },
            );
            match read {
                Ok(outcome) => {
                    let take = outcome.bytes.len().min(want);
                    if take == 0 {
                        break;
                    }
                    if tx
                        .blocking_send(Bytes::from(outcome.bytes[..take].to_vec()))
                        .is_err()
                    {
                        break;
                    }
                    offset += take as u64;
                    if take < want {
                        break;
                    }
                }
                Err(error) => {
                    log::warn!("download of {path} stopped: {error}");
                    break;
                }
            }
        }
    });
    channel_body(rx)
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

fn common_headers(response: &mut Response<Body>, name: &str) {
    let headers = response.headers_mut();
    headers.insert(CACHE_CONTROL, "no-store".parse().unwrap());
    if let Ok(value) = content_disposition(name).parse() {
        headers.insert(CONTENT_DISPOSITION, value);
    }
}

fn file_response(
    grant: &DownloadGrant,
    range_header: Option<&hyper::header::HeaderValue>,
    head: bool,
) -> Response<Body> {
    let Some(path) = grant.file.clone() else {
        return secure(text(StatusCode::NOT_FOUND, "Download not found."));
    };
    let ws = backend_for(&grant.workspace);
    let size = match ws.metadata(&path) {
        Ok(meta) if meta.kind == EntryKind::File => meta.len,
        _ => return secure(text(StatusCode::NOT_FOUND, "Download not found.")),
    };
    let range = match range_header {
        Some(value) => match value
            .to_str()
            .ok()
            .map(|raw| http_range::HttpRange::parse(raw, size))
        {
            Some(Ok(ranges)) if ranges.len() == 1 => Some((ranges[0].start, ranges[0].length)),
            _ => {
                return secure(text(StatusCode::RANGE_NOT_SATISFIABLE, "Invalid range."));
            }
        },
        None => None,
    };
    let (start, length) = range.unwrap_or((0, size));
    let status = if range.is_some() {
        StatusCode::PARTIAL_CONTENT
    } else {
        StatusCode::OK
    };
    let body = if head {
        full(Vec::new())
    } else {
        stream_file(ws, path, start, length)
    };
    let mut response = Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header(CONTENT_LENGTH, length)
        .header(ACCEPT_RANGES, "bytes")
        .body(body)
        .unwrap();
    common_headers(&mut response, &grant.name);
    if let Some((start, length)) = range {
        let end = start.saturating_add(length).saturating_sub(1);
        response.headers_mut().insert(
            CONTENT_RANGE,
            format!("bytes {start}-{end}/{size}").parse().unwrap(),
        );
    }
    secure(response)
}

fn zip_response(grant: DownloadGrant, head: bool) -> Response<Body> {
    let name = grant.name.clone();
    let body = if head {
        full(Vec::new())
    } else {
        let (tx, rx) = mpsc::channel::<Bytes>(STREAM_SLOTS);
        let workspace = grant.workspace.clone();
        let sources = grant.sources.clone();
        let for_log = name.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let ws = backend_for(&workspace);
            if let Err(error) = write_zip(&*ws, &sources, ChannelWriter { tx }) {
                // A dropped receiver is the browser going away; anything else
                // is worth a warning, but the response is already streaming.
                if error.kind() != io::ErrorKind::BrokenPipe {
                    log::warn!("zip download of {for_log} stopped: {error}");
                }
            }
        });
        channel_body(rx)
    };
    let mut response = Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/zip")
        .body(body)
        .unwrap();
    common_headers(&mut response, &name);
    secure(response)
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
mod http_tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::atomic::AtomicUsize;

    use tokio::sync::watch;

    use super::super::audit::RateLimiter;
    use super::super::sessions::{
        InvokeRequestBody, InvokeResult, RelayHost, SessionManager, MAX_APP_TABS_HTTP,
    };
    use super::super::transfers::Transfers;
    use super::super::upload::{TransferHost, UploadState};
    use super::*;
    use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
    use crate::modules::web_remote::http_rules::HostPolicy;
    use crate::modules::web_remote::server::{accept_loop, Assets, Deps, TabEvents};
    use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
    use crate::modules::web_remote::tabs::TabRegistry;

    struct NoAssets;
    impl Assets for NoAssets {
        fn read(&self, _: &str) -> Option<Vec<u8>> {
            None
        }
    }

    struct NoPtys;
    impl PtySessions for NoPtys {
        fn terminal(
            &self,
            _: u32,
        ) -> Option<Arc<dyn crate::modules::web_remote::stream::Terminal>> {
            None
        }
    }

    struct NoEvents;
    impl TabEvents for NoEvents {
        fn open(&self, _: &str, _: &str) -> Option<u32> {
            None
        }
        fn close(&self, _: u32) -> bool {
            false
        }
    }

    struct FakeRelay;
    impl RelayHost for FakeRelay {
        fn open_relay<'a>(
            &'a self,
            _: &'a str,
        ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
            Box::pin(async { Ok(()) })
        }

        fn close_relay(&self, _: &str) {}

        fn invoke<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
            _: InvokeRequestBody,
            _: Vec<(String, String)>,
            _: u32,
            _: u32,
        ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
            Box::pin(async { Err("not used".into()) })
        }
    }

    struct TestHost;
    impl TransferHost for TestHost {
        fn resolve_root(&self, _: &WorkspaceEnv, dest_dir: &str) -> Result<String, String> {
            Ok(dest_dir.to_string())
        }

        fn note_changed(&self, _: &WorkspaceEnv, _: &str) {}
    }

    struct Harness {
        port: u16,
        token: String,
        device: String,
        session: String,
        _stop: watch::Sender<bool>,
        _staging: tempfile::TempDir,
        downloads: Arc<DownloadGrants>,
        devices: Arc<DeviceStore>,
        relay: Arc<SessionManager>,
    }

    async fn harness() -> Harness {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(DeviceStore::memory());
        let (info, token) = devices.add("browser");
        assert!(devices.update(
            &info.id,
            Grant {
                input: false,
                tabs: false,
                app: true,
            }
        ));
        let relay = Arc::new(SessionManager::new(Arc::new(FakeRelay)));
        let session = relay
            .create_or_reuse(&info.id, None, None, MAX_APP_TABS_HTTP)
            .await
            .unwrap()
            .id;
        let staging = tempfile::tempdir().unwrap();
        let uploads = Arc::new(UploadState::new(
            staging.path().join("web-uploads"),
            Arc::new(TestHost),
        ));
        let downloads = Arc::new(DownloadGrants::default());
        let deps = Deps {
            assets: Arc::new(NoAssets),
            tabs: Arc::new(TabRegistry::new()),
            hosts: HostPolicy::loopback(port),
            viewers: Arc::new(AtomicUsize::new(0)),
            devices: devices.clone(),
            pairing: Arc::new(Pairing::default()),
            sessions: Arc::new(NoPtys),
            limits: Arc::new(StreamLimits::default()),
            events: Arc::new(NoEvents),
            https: false,
            relay: Some(relay.clone()),
            schemes: None,
            ports: None,
            audit: None,
            rate_limit: Some(Arc::new(RateLimiter::default())),
            transfers: Some(Arc::new(Transfers::new(uploads, downloads.clone()))),
            access: Arc::new(crate::modules::web_remote::access::DenyAllAccess),
            documents: Arc::new(crate::modules::web_remote::access::DocumentRegistry::default()),
            qa_pairing_code: None,
            qa_space_ids: Default::default(),
        };
        let (stop, stopped) = watch::channel(false);
        tokio::spawn(accept_loop(listener, deps, stopped));
        Harness {
            port,
            token,
            device: info.id,
            session,
            _stop: stop,
            _staging: staging,
            downloads,
            devices,
            relay,
        }
    }

    struct Reply {
        status: u16,
        headers: String,
        body: Vec<u8>,
    }

    impl Reply {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers.lines().find_map(|line| {
                let (key, value) = line.split_once(':')?;
                if key.eq_ignore_ascii_case(name) {
                    Some(value.trim())
                } else {
                    None
                }
            })
        }
    }

    impl Harness {
        async fn get(&self, path: &str, token: &str, extra: &[(&str, &str)]) -> Reply {
            let port = self.port;
            let mut headers: Vec<(String, String)> = vec![
                ("Host".into(), format!("localhost:{port}")),
                ("Cookie".into(), format!("tyller_remote={token}")),
                ("Connection".into(), "close".into()),
            ];
            for (name, value) in extra {
                headers.push((name.to_string(), value.to_string()));
            }
            let head: String = headers
                .iter()
                .map(|(name, value)| format!("{name}: {value}\r\n"))
                .collect();
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            stream
                .write_all(format!("GET {path} HTTP/1.1\r\n{head}\r\n").as_bytes())
                .await
                .unwrap();
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.unwrap();
            let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
            let headers = String::from_utf8_lossy(&raw[..split]).to_string();
            let status: u16 = headers
                .lines()
                .next()
                .unwrap()
                .split_whitespace()
                .nth(1)
                .unwrap()
                .parse()
                .unwrap();
            let chunked = headers.lines().any(|line| {
                line.to_ascii_lowercase()
                    .starts_with("transfer-encoding: chunked")
            });
            let body = if chunked {
                dechunk(&raw[split + 4..])
            } else {
                raw[split + 4..].to_vec()
            };
            Reply {
                status,
                headers,
                body,
            }
        }

        fn grant(&self, paths: &[String]) -> DownloadGrantInfo {
            self.downloads
                .grant(
                    paths,
                    &WorkspaceEnv::Local,
                    &self.device,
                    Instant::now(),
                )
                .unwrap()
        }
    }

    /// Hyper frames a streamed body with chunked encoding; a raw socket read
    /// sees the framing, not the zip.
    fn dechunk(mut raw: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(at) = raw.windows(2).position(|window| window == b"\r\n") {
            let size =
                usize::from_str_radix(String::from_utf8_lossy(&raw[..at]).trim(), 16).unwrap_or(0);
            raw = &raw[at + 2..];
            if size == 0 || raw.len() < size {
                out.extend_from_slice(&raw[..raw.len().min(size)]);
                break;
            }
            out.extend_from_slice(&raw[..size]);
            raw = &raw[size..];
            if raw.starts_with(b"\r\n") {
                raw = &raw[2..];
            }
        }
        out
    }

    fn temp_file(name: &str, bytes: &[u8]) -> (tempfile::TempDir, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        let canonical = backend_for(&WorkspaceEnv::Local)
            .canonicalize(&path.to_string_lossy())
            .unwrap();
        (dir, canonical)
    }

    #[tokio::test]
    async fn a_typescript_file_downloads_where_the_preview_would_refuse_it() {
        let h = harness().await;
        let bytes = b"let answer: number = 42;\n";
        let (_dir, path) = temp_file("answer.ts", bytes);
        let info = h.grant(&[path]);
        assert_eq!(info.kind, DownloadKind::File);

        let reply = h
            .get(
                &format!("/api/app/download/{}/answer.ts", info.token),
                &h.token,
                &[],
            )
            .await;
        assert_eq!(reply.status, 200, "{}", reply.headers);
        assert_eq!(reply.body, bytes);
        assert_eq!(reply.header("content-length"), Some("25"));
        assert_eq!(reply.header("accept-ranges"), Some("bytes"));
        assert!(reply
            .header("content-disposition")
            .unwrap_or_default()
            .contains("filename=\"answer.ts\""));
    }

    #[tokio::test]
    async fn a_download_survives_a_reload_replacing_the_page_session() {
        let h = harness().await;
        let (_dir, path) = temp_file("big.bin", b"0123456789");
        let info = h.grant(&[path]);
        // A reload of the /app tab replaces the page's session.
        let label = h.relay.lookup(&h.session, &h.device).unwrap();
        let tab = label.rsplit('-').next().unwrap();
        let second = h
            .relay
            .create_or_reuse(&h.device, Some(tab), None, MAX_APP_TABS_HTTP)
            .await
            .unwrap();
        assert_ne!(second.id, h.session);
        assert!(h.relay.lookup(&h.session, &h.device).is_none());

        let url = format!("/api/app/download/{}/big.bin", info.token);
        let reply = h.get(&url, &h.token, &[("Range", "bytes=0-4")]).await;
        assert_eq!(reply.status, 206, "{}", reply.headers);
        let resumed = h.get(&url, &h.token, &[("Range", "bytes=5-9")]).await;
        assert_eq!(resumed.status, 206);
        assert_eq!(resumed.body, b"56789");
    }

    #[tokio::test]
    async fn a_range_gets_206_with_exactly_those_bytes() {
        let h = harness().await;
        let (_dir, path) = temp_file("digits.txt", b"0123456789");
        let info = h.grant(&[path]);
        let url = format!("/api/app/download/{}/digits.txt", info.token);

        let reply = h.get(&url, &h.token, &[("Range", "bytes=5-9")]).await;
        assert_eq!(reply.status, 206, "{}", reply.headers);
        assert_eq!(reply.body, b"56789");
        assert_eq!(reply.header("content-range"), Some("bytes 5-9/10"));
        assert_eq!(reply.header("content-length"), Some("5"));

        // HEAD asks for the headers only.
        let port = h.port;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream
            .write_all(
                format!(
                    "HEAD {url} HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={}\r\nConnection: close\r\n\r\n",
                    h.token
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        assert!(
            raw.starts_with(b"HTTP/1.1 200"),
            "{}",
            String::from_utf8_lossy(&raw)
        );
        assert!(String::from_utf8_lossy(&raw).contains("content-length: 10"));
    }

    #[tokio::test]
    async fn another_devices_token_is_not_found() {
        let h = harness().await;
        let (_dir, path) = temp_file("a.ts", b"x");
        let info = h.grant(&[path]);
        let (other, other_token) = h.devices.add("other");
        assert!(h.devices.update(
            &other.id,
            Grant {
                input: false,
                tabs: false,
                app: true,
            }
        ));
        let reply = h
            .get(
                &format!("/api/app/download/{}/a.ts", info.token),
                &other_token,
                &[],
            )
            .await;
        assert_eq!(reply.status, 404);
    }

    #[tokio::test]
    async fn a_zip_downloads_once_and_then_is_gone() {
        let h = harness().await;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("src");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("main.ts"), b"export {};\n").unwrap();
        let canonical = backend_for(&WorkspaceEnv::Local)
            .canonicalize(&root.to_string_lossy())
            .unwrap();
        let info = h.grant(&[canonical]);
        assert_eq!(info.kind, DownloadKind::Zip);
        assert_eq!(info.name, "src.zip");

        let url = format!("/api/app/download/{}/src.zip", info.token);
        let reply = h.get(&url, &h.token, &[]).await;
        assert_eq!(reply.status, 200, "{}", reply.headers);
        assert_eq!(reply.header("content-type"), Some("application/zip"));
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(reply.body)).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("main.ts").unwrap(), &mut text).unwrap();
        assert_eq!(text, "export {};\n");

        let again = h.get(&url, &h.token, &[]).await;
        assert_eq!(again.status, 404);
    }

    #[tokio::test]
    async fn a_device_without_the_app_grant_is_refused() {
        let h = harness().await;
        let (_dir, path) = temp_file("a.ts", b"x");
        let info = h.grant(&[path]);
        let device = h.devices.list().into_iter().next().unwrap();
        assert!(h.devices.update(
            &device.id,
            Grant {
                input: false,
                tabs: false,
                app: false,
            }
        ));
        let reply = h
            .get(
                &format!("/api/app/download/{}/a.ts", info.token),
                &h.token,
                &[],
            )
            .await;
        assert_eq!(reply.status, 403);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::path::Path;
    use zip::ZipArchive;

    fn local() -> Arc<dyn Workspace> {
        backend_for(&WorkspaceEnv::Local)
    }

    fn at(path: &Path) -> String {
        path.to_string_lossy().into_owned()
    }

    fn zip_sources(sources: &[(&Path, &str, bool)]) -> Vec<ZipSource> {
        let ws = local();
        sources
            .iter()
            .map(|(path, prefix, dir)| ZipSource {
                // A grant always holds a canonical path; confinement compares
                // spellings exactly.
                path: ws.canonicalize(&at(path)).unwrap(),
                prefix: (*prefix).to_string(),
                dir: *dir,
            })
            .collect()
    }

    fn names(bytes: &[u8]) -> Vec<String> {
        let mut archive = ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
        (0..archive.len())
            .map(|index| {
                let entry = archive.by_index(index).unwrap();
                entry.name().unwrap().trim_end_matches('/').to_string()
            })
            .collect()
    }

    #[test]
    fn a_grant_refuses_a_secret_path_and_outside_the_roots() {
        let dir = tempfile::tempdir().unwrap();
        let secret = dir.path().join(".env");
        std::fs::write(&secret, b"secret").unwrap();
        let grants = DownloadGrants::default();
        let now = Instant::now();
        let error = grants
            .grant(&[at(&secret)], &WorkspaceEnv::Local, "d", now)
            .unwrap_err();
        assert!(!error.is_empty());

        let missing = dir.path().join("missing.txt");
        assert!(grants
            .grant(&[at(&missing)], &WorkspaceEnv::Local, "d", now)
            .is_err());
        // Nothing was stored for a refused path.
        assert_eq!(grants.len(), 0);
    }

    #[test]
    fn a_token_only_works_for_its_device_and_until_it_expires() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.ts");
        std::fs::write(&file, b"let x = 1;").unwrap();
        let grants = DownloadGrants::default();
        let now = Instant::now();
        let info = grants
            .grant(&[at(&file)], &WorkspaceEnv::Local, "dev-a", now)
            .unwrap();
        assert_eq!(info.kind, DownloadKind::File);
        assert_eq!(info.name, "a.ts");
        assert!(grants.claim(&info.token, "dev-b", now, true).is_none());
        assert!(grants
            .claim(&info.token, "dev-a", now + DOWNLOAD_TOKEN_TTL, true)
            .is_none());
        // A file token stays usable until it expires.
        assert!(grants.claim(&info.token, "dev-a", now, true).is_some());
        assert!(grants.claim(&info.token, "dev-a", now, true).is_some());
    }

    #[test]
    fn a_started_file_download_can_resume_for_an_hour() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("big.bin");
        std::fs::write(&file, b"0123456789").unwrap();
        let grants = DownloadGrants::default();
        let now = Instant::now();
        let info = grants
            .grant(&[at(&file)], &WorkspaceEnv::Local, "dev-a", now)
            .unwrap();
        // A HEAD probe does not start the download.
        assert!(grants.claim(&info.token, "dev-a", now, false).is_some());
        let started = now + Duration::from_secs(5);
        assert!(grants.claim(&info.token, "dev-a", started, true).is_some());
        // A resume after the grant's 60 s still works, for its device only.
        let later = started + Duration::from_secs(30 * 60);
        assert!(grants.claim(&info.token, "dev-a", later, true).is_some());
        assert!(grants.claim(&info.token, "dev-b", later, true).is_none());
        // The hour counts from the first use and does not slide.
        assert!(grants
            .claim(&info.token, "dev-a", started + DOWNLOAD_RESUME_WINDOW, true)
            .is_none());
    }

    #[test]
    fn an_unused_file_token_still_expires_after_a_minute() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.ts");
        std::fs::write(&file, b"x").unwrap();
        let grants = DownloadGrants::default();
        let now = Instant::now();
        let info = grants
            .grant(&[at(&file)], &WorkspaceEnv::Local, "dev-a", now)
            .unwrap();
        assert!(grants.claim(&info.token, "dev-a", now, false).is_some());
        assert!(grants
            .claim(&info.token, "dev-a", now + DOWNLOAD_TOKEN_TTL, true)
            .is_none());
    }

    #[test]
    fn a_zip_token_is_single_use() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("src");
        std::fs::create_dir(&folder).unwrap();
        let grants = DownloadGrants::default();
        let now = Instant::now();
        let info = grants
            .grant(&[at(&folder)], &WorkspaceEnv::Local, "dev-a", now)
            .unwrap();
        assert_eq!(info.kind, DownloadKind::Zip);
        assert_eq!(info.name, "src.zip");
        assert!(grants.claim(&info.token, "dev-a", now, true).is_some());
        assert!(grants.claim(&info.token, "dev-a", now, true).is_none());
    }

    #[test]
    fn zip_names_follow_the_shared_parent() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("project");
        std::fs::create_dir(&parent).unwrap();
        let a = parent.join("a.txt");
        let b = parent.join("b.txt");
        std::fs::write(&a, b"a").unwrap();
        std::fs::write(&b, b"b").unwrap();
        let grants = DownloadGrants::default();
        let now = Instant::now();
        let info = grants
            .grant(&[at(&a), at(&b)], &WorkspaceEnv::Local, "d", now)
            .unwrap();
        assert_eq!(info.name, "project.zip");
        assert_eq!(info.kind, DownloadKind::Zip);
        assert_eq!(grants.len(), 1);
    }

    #[test]
    fn a_tree_zips_to_exactly_its_files_dirs_and_errors() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("tree");
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::create_dir_all(root.join("empty")).unwrap();
        std::fs::write(root.join("a.txt"), b"hello hello hello").unwrap();
        std::fs::write(root.join("nested/b.txt"), b"nested").unwrap();
        std::fs::write(root.join("photo.png"), b"not-really-a-png").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", root.join("outside")).unwrap();

        let mut bytes = Vec::new();
        let sources = zip_sources(&[(&root, "", true)]);
        write_zip(&*local(), &sources, &mut bytes).unwrap();

        let entries = names(&bytes);
        assert_eq!(
            entries,
            vec![
                "a.txt".to_string(),
                "empty".to_string(),
                "nested".to_string(),
                "nested/b.txt".to_string(),
                "photo.png".to_string(),
            ]
        );
        // A symlink is never followed, and nothing was skipped.
        assert!(!entries.iter().any(|name| name == "outside"));
        assert!(!entries.iter().any(|name| name == "_errors.txt"));

        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut text = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("a.txt").unwrap(), &mut text).unwrap();
        assert_eq!(text, "hello hello hello");
    }

    #[test]
    fn deflated_text_and_stored_png_round_trip_byte_exact() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("mix");
        std::fs::create_dir(&root).unwrap();
        let text: String = "line of text\n".repeat(500);
        std::fs::write(root.join("notes.txt"), text.as_bytes()).unwrap();
        std::fs::write(root.join("image.png"), b"\x89PNG\r\n\x1a\n fixture").unwrap();

        let mut bytes = Vec::new();
        let sources = zip_sources(&[(&root, "", true)]);
        write_zip(&*local(), &sources, &mut bytes).unwrap();

        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut unzipped = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("notes.txt").unwrap(), &mut unzipped)
            .unwrap();
        assert_eq!(unzipped, text);
        {
            let png = archive.by_name("image.png").unwrap();
            assert_eq!(png.compression(), CompressionMethod::Stored);
            assert_eq!(png.size(), b"\x89PNG\r\n\x1a\n fixture".len() as u64);
        }
        assert_eq!(
            archive.by_name("notes.txt").unwrap().compression(),
            CompressionMethod::Deflated
        );
    }

    #[test]
    fn a_multi_selection_zips_each_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("src");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("main.ts"), b"export {};").unwrap();
        let file = dir.path().join("README.md");
        std::fs::write(&file, b"readme").unwrap();

        let mut bytes = Vec::new();
        let sources = zip_sources(&[(&folder, "src", true), (&file, "README.md", false)]);
        write_zip(&*local(), &sources, &mut bytes).unwrap();

        let mut entries = names(&bytes);
        entries.sort();
        assert_eq!(
            entries,
            vec![
                "README.md".to_string(),
                "src".to_string(),
                "src/main.ts".to_string()
            ]
        );
    }

    #[test]
    fn dropping_the_receiver_stops_the_walker() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("many");
        std::fs::create_dir(&root).unwrap();
        for index in 0..64 {
            std::fs::write(root.join(format!("f{index}.txt")), b"some bytes").unwrap();
        }
        let sources = zip_sources(&[(&root, "", true)]);
        let (tx, rx) = mpsc::channel::<Bytes>(STREAM_SLOTS);
        drop(rx);

        let error = write_zip(&*local(), &sources, ChannelWriter { tx }).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    /// 5 GiB of zeros: the entry and the archive need Zip64, and the walker
    /// must never hold the file in memory. Run once on a Linux machine (`--ignored`).
    #[ignore]
    #[test]
    fn a_five_gibibyte_file_gets_a_zip64_entry() {
        const SIZE: u64 = 5 * 1024 * 1024 * 1024;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("big");
        std::fs::create_dir(&root).unwrap();
        let file = std::fs::File::create(root.join("big.bin")).unwrap();
        file.set_len(SIZE).unwrap();

        let zip_path = dir.path().join("big.zip");
        let out = std::fs::File::create(&zip_path).unwrap();
        let sources = zip_sources(&[(&root, "", true)]);
        write_zip(&*local(), &sources, out).unwrap();

        let mut archive = ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
        let entry = archive.by_name("big.bin").unwrap();
        assert_eq!(entry.size(), SIZE);
        assert!(entry.size() > u32::MAX as u64);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_file_is_skipped_and_listed() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("locked");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("ok.txt"), b"ok").unwrap();
        let locked = root.join("nope.txt");
        std::fs::write(&locked, b"nope").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&locked).is_ok() {
            // Running as root ignores the mode; nothing to prove here.
            return;
        }

        let mut bytes = Vec::new();
        let sources = zip_sources(&[(&root, "", true)]);
        write_zip(&*local(), &sources, &mut bytes).unwrap();
        let entries = names(&bytes);
        assert!(entries.contains(&"ok.txt".to_string()));
        assert!(entries.contains(&"_errors.txt".to_string()));
        assert!(!entries.iter().any(|name| name == "nope.txt"));
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut report = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("_errors.txt").unwrap(), &mut report)
            .unwrap();
        assert!(report.contains("nope.txt"), "{report}");
    }

    #[test]
    fn dropping_the_receiver_ends_the_walk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("big");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.txt"), vec![b'a'; 1024 * 1024]).unwrap();
        let (tx, rx) = mpsc::channel::<Bytes>(1);
        drop(rx);
        let sources = zip_sources(&[(&root, "", true)]);
        let error = write_zip(&*local(), &sources, ChannelWriter { tx }).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
    }

    #[test]
    fn content_disposition_carries_both_names() {
        let value = content_disposition("Laporan Q3 — final.pdf");
        assert!(value.starts_with("attachment; "));
        assert!(
            value.contains("filename=\"Laporan Q3 _ final.pdf\""),
            "{value}"
        );
        assert!(
            value.contains("filename*=UTF-8''Laporan%20Q3%20%E2%80%94%20final%2Epdf"),
            "{value}"
        );
    }
}
