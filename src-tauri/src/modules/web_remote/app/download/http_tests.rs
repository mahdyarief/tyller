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
