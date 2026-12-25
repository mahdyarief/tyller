use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicUsize;
use std::sync::Mutex;

use tokio::sync::watch;

use super::super::audit::RateLimiter;
use super::super::transfers::Transfers;
use super::*;
use crate::modules::web_remote::app::sessions::{
    InvokeRequestBody, InvokeResult, RelayHost, SessionManager, MAX_APP_TABS_HTTP,
};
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

struct TestHost {
    registry: WorkspaceRegistry,
    notes: Mutex<Vec<String>>,
}

impl TransferHost for TestHost {
    fn resolve_root(&self, workspace: &WorkspaceEnv, dest_dir: &str) -> Result<String, String> {
        let ws = backend_for(workspace);
        resolve_authorized_root(&*ws, dest_dir, &self.registry)
    }

    fn note_changed(&self, _: &WorkspaceEnv, path: &str) {
        self.notes.lock().unwrap().push(path.to_string());
    }
}

struct Harness {
    port: u16,
    token: String,
    session: String,
    _stop: watch::Sender<bool>,
    dest: tempfile::TempDir,
    staging: tempfile::TempDir,
    state: Arc<UploadState>,
    devices: Arc<DeviceStore>,
    rate_limit: Arc<RateLimiter>,
    transfers: Arc<Transfers>,
    _host: Arc<TestHost>,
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
    let dest = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost {
        registry: WorkspaceRegistry::default(),
        notes: Mutex::new(Vec::new()),
    });
    host.registry.authorize(dest.path()).unwrap();
    let uploads = Arc::new(UploadState::new(
        staging.path().join("web-uploads"),
        host.clone(),
    ));
    let rate_limit = Arc::new(RateLimiter::default());
    let transfers = Arc::new(Transfers::new(
        uploads.clone(),
        Arc::new(super::super::download::DownloadGrants::default()),
    ));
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
        relay: Some(relay),
        schemes: None,
        ports: None,
        audit: None,
        rate_limit: Some(rate_limit.clone()),
        transfers: Some(Arc::clone(&transfers)),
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
        session,
        _stop: stop,
        dest,
        staging,
        state: uploads,
        devices,
        rate_limit,
        transfers,
        _host: host,
    }
}

impl Harness {
    async fn call(
        &self,
        method: &str,
        path: &str,
        extra: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, Vec<u8>) {
        self.call_with(method, path, &self.token, extra, body).await
    }

    async fn call_with(
        &self,
        method: &str,
        path: &str,
        token: &str,
        extra: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, Vec<u8>) {
        let port = self.port;
        let mut headers: Vec<(String, String)> = vec![
            ("Host".into(), format!("localhost:{port}")),
            ("Origin".into(), format!("http://localhost:{port}")),
            ("X-Tyller-Remote".into(), "1".into()),
            ("Cookie".into(), format!("tyller_remote={token}")),
            ("Content-Length".into(), body.len().to_string()),
            ("Connection".into(), "close".into()),
        ];
        for (name, value) in extra {
            headers.retain(|(existing, _)| !existing.eq_ignore_ascii_case(name));
            if !value.is_empty() {
                headers.push((name.to_string(), value.to_string()));
            }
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
            .write_all(format!("{method} {path} HTTP/1.1\r\n{head}\r\n").as_bytes())
            .await
            .unwrap();
        stream.write_all(body).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let status: u16 = String::from_utf8_lossy(&raw[..split])
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, raw[split + 4..].to_vec())
    }

    async fn begin(&self, files: &[(&str, u64)], dirs: &[&str]) -> (u16, serde_json::Value) {
        let body = serde_json::json!({
            "session": self.session,
            "destDir": self.dest.path().to_string_lossy(),
            "workspace": { "kind": "local" },
            "conflict": "rename",
            "files": files.iter().map(|(path, size)| serde_json::json!({
                "path": path, "size": size
            })).collect::<Vec<_>>(),
            "dirs": dirs,
        });
        let (status, bytes) = self
            .call(
                "POST",
                "/api/app/upload",
                &[],
                serde_json::to_vec(&body).unwrap().as_slice(),
            )
            .await;
        let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, value)
    }
}

#[tokio::test]
async fn begin_two_chunks_and_finish_puts_the_bytes_on_disk() {
    let h = harness().await;
    let (status, begun) = h
        .begin(&[("hello.txt", 10), ("sub/inner.txt", 3)], &[])
        .await;
    assert_eq!(status, 200, "{begun}");
    let id = begun["uploadId"].as_str().unwrap().to_string();
    assert_eq!(begun["chunkSize"], serde_json::json!(UPLOAD_CHUNK_BYTES));

    let (status, body) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}?file=0&offset=0"),
            &[],
            b"hello",
        )
        .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["received"],
        serde_json::json!(5)
    );
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}?file=0&offset=5"),
            &[],
            b"world",
        )
        .await;
    assert_eq!(status, 200);
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}?file=1&offset=0"),
            &[],
            b"end",
        )
        .await;
    assert_eq!(status, 200);

    let (status, body) = h
        .call("POST", &format!("/api/app/upload/{id}/finish"), &[], b"")
        .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let finished: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(finished["entries"].as_array().unwrap().len(), 2);
    assert_eq!(
        std::fs::read(h.dest.path().join("hello.txt")).unwrap(),
        b"helloworld"
    );
    assert_eq!(
        std::fs::read(h.dest.path().join("sub/inner.txt")).unwrap(),
        b"end"
    );
    assert_eq!(h.state.len(), 0);
    assert_eq!(
        std::fs::read_dir(h.staging.path().join("web-uploads"))
            .unwrap()
            .count(),
        0
    );
}

#[tokio::test]
async fn a_wrong_offset_answers_409_with_the_acknowledged_size() {
    let h = harness().await;
    let (_, begun) = h.begin(&[("a.txt", 4)], &[]).await;
    let id = begun["uploadId"].as_str().unwrap();
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}?file=0&offset=0"),
            &[],
            b"ab",
        )
        .await;
    assert_eq!(status, 200);
    let (status, body) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}?file=0&offset=0"),
            &[],
            b"ab",
        )
        .await;
    assert_eq!(status, 409, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap()["received"],
        serde_json::json!(2)
    );
}

#[tokio::test]
async fn every_upload_route_refuses_a_device_without_the_app_grant() {
    let h = harness().await;
    let (status, begun) = h.begin(&[("a.txt", 1)], &[]).await;
    assert_eq!(status, 200);
    let id = begun["uploadId"].as_str().unwrap().to_string();

    let device = h.devices.list().into_iter().next().unwrap();
    assert!(h.devices.update(
        &device.id,
        Grant {
            input: false,
            tabs: false,
            app: false,
        }
    ));

    for (method, path, body) in [
        ("POST", "/api/app/upload".to_string(), b"{}".to_vec()),
        (
            "PUT",
            format!("/api/app/upload/{id}?file=0&offset=0"),
            b"x".to_vec(),
        ),
        (
            "PUT",
            format!("/api/app/upload/{id}/batch?files=0"),
            b"x".to_vec(),
        ),
        ("POST", format!("/api/app/upload/{id}/finish"), Vec::new()),
        ("DELETE", format!("/api/app/upload/{id}"), Vec::new()),
    ] {
        let (status, _) = h.call(method, &path, &[], &body).await;
        assert_eq!(status, 403, "{method} {path}");
    }
}

#[tokio::test]
async fn a_missing_client_header_or_a_foreign_origin_is_refused() {
    let h = harness().await;
    let (_, begun) = h.begin(&[("a.txt", 1)], &[]).await;
    let id = begun["uploadId"].as_str().unwrap();
    for extra in [
        vec![("X-Tyller-Remote", "")],
        vec![("Origin", "http://evil.example")],
    ] {
        for path in [
            format!("/api/app/upload/{id}?file=0&offset=0"),
            format!("/api/app/upload/{id}/batch?files=0"),
        ] {
            let (status, _) = h.call("PUT", &path, &extra, b"x").await;
            assert_eq!(status, 403, "{extra:?} {path}");
        }
    }
}

#[tokio::test]
async fn another_devices_upload_is_not_found() {
    let h = harness().await;
    let (status, begun) = h.begin(&[("a.txt", 1)], &[]).await;
    assert_eq!(status, 200);
    let id = begun["uploadId"].as_str().unwrap().to_string();

    let (other, other_token) = h.devices.add("other");
    assert!(h.devices.update(
        &other.id,
        Grant {
            input: false,
            tabs: false,
            app: true,
        }
    ));

    let (status, _) = h
        .call_with(
            "PUT",
            &format!("/api/app/upload/{id}?file=0&offset=0"),
            &other_token,
            &[],
            b"x",
        )
        .await;
    assert_eq!(status, 404);
    let (status, _) = h
        .call_with(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files=0"),
            &other_token,
            &[],
            b"x",
        )
        .await;
    assert_eq!(status, 404);
    let (status, _) = h
        .call_with(
            "DELETE",
            &format!("/api/app/upload/{id}"),
            &other_token,
            &[],
            b"",
        )
        .await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn chunk_requests_never_touch_the_command_limiter() {
    let h = harness().await;
    // A booting page already used up this device's command budget.
    for _ in 0..super::super::audit::RATE_MAX_CALLS {
        assert!(h.rate_limit.check("dev-unused"));
    }
    // Fill the device's own command bucket.
    let device = h.devices.list().into_iter().next().unwrap();
    for _ in 0..super::super::audit::RATE_MAX_CALLS {
        assert!(h.rate_limit.check(&device.id));
    }
    // Uploads still work: they have their own budget.
    let (status, begun) = h.begin(&[("a.txt", 2), ("b.txt", 2)], &[]).await;
    assert_eq!(status, 200, "{begun}");
    let id = begun["uploadId"].as_str().unwrap();
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}?file=0&offset=0"),
            &[],
            b"ab",
        )
        .await;
    assert_eq!(status, 200);
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files=1"),
            &[],
            b"cd",
        )
        .await;
    assert_eq!(status, 200);

    // ...and the command limiter is still exactly as full as before.
    let invoke =
        serde_json::json!({ "session": h.session, "cmd": "pty_list_shells", "args": {} });
    let (status, _) = h
        .call(
            "POST",
            "/api/app/invoke",
            &[],
            serde_json::to_vec(&invoke).unwrap().as_slice(),
        )
        .await;
    assert_eq!(status, 429);
}

#[tokio::test]
async fn a_batch_writes_several_files_and_finish_imports_them() {
    let h = harness().await;
    let (status, begun) = h.begin(&[("a.txt", 5), ("b.txt", 3)], &[]).await;
    assert_eq!(status, 200, "{begun}");
    assert_eq!(begun["batchMaxFiles"], serde_json::json!(MAX_BATCH_FILES));
    let id = begun["uploadId"].as_str().unwrap().to_string();
    let (status, body) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files=0,1"),
            &[],
            b"helloend",
        )
        .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        value["files"],
        serde_json::json!([
            { "index": 0, "received": 5 },
            { "index": 1, "received": 3 }
        ])
    );
    let (status, body) = h
        .call("POST", &format!("/api/app/upload/{id}/finish"), &[], b"")
        .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert_eq!(
        std::fs::read(h.dest.path().join("a.txt")).unwrap(),
        b"hello"
    );
    assert_eq!(std::fs::read(h.dest.path().join("b.txt")).unwrap(), b"end");
}

#[tokio::test]
async fn a_batch_with_a_wrong_body_length_is_refused_and_writes_nothing() {
    let h = harness().await;
    let (status, begun) = h.begin(&[("a.txt", 5), ("b.txt", 3)], &[]).await;
    assert_eq!(status, 200, "{begun}");
    let id = begun["uploadId"].as_str().unwrap().to_string();
    let (status, body) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files=0,1"),
            &[],
            b"hello",
        )
        .await;
    assert_eq!(status, 400, "{}", String::from_utf8_lossy(&body));
    let staged = h.staging.path().join("web-uploads").join(&id);
    assert_eq!(std::fs::metadata(staged.join("a.txt")).unwrap().len(), 0);
    assert_eq!(std::fs::metadata(staged.join("b.txt")).unwrap().len(), 0);
}

#[tokio::test]
async fn a_batch_with_bad_indices_is_refused() {
    let h = harness().await;
    let (status, begun) = h.begin(&[("a.txt", 5), ("b.txt", 3)], &[]).await;
    assert_eq!(status, 200, "{begun}");
    let id = begun["uploadId"].as_str().unwrap().to_string();
    for files in ["1,0", "0,0", "5", "x", ""] {
        let (status, body) = h
            .call(
                "PUT",
                &format!("/api/app/upload/{id}/batch?files={files}"),
                &[],
                b"helloend",
            )
            .await;
        assert_eq!(status, 400, "{files}: {}", String::from_utf8_lossy(&body));
    }
    let too_many: Vec<String> = (0..=MAX_BATCH_FILES).map(|i| i.to_string()).collect();
    let (status, body) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files={}", too_many.join(",")),
            &[],
            &[],
        )
        .await;
    assert_eq!(status, 413, "{}", String::from_utf8_lossy(&body));
}

#[tokio::test]
async fn a_batch_with_a_partial_file_returns_409_with_the_file_list() {
    let h = harness().await;
    let (status, begun) = h.begin(&[("a.txt", 4), ("b.txt", 4)], &[]).await;
    assert_eq!(status, 200, "{begun}");
    let id = begun["uploadId"].as_str().unwrap().to_string();
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}?file=0&offset=0"),
            &[],
            b"ab",
        )
        .await;
    assert_eq!(status, 200);
    let (status, body) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files=0,1"),
            &[],
            b"abcdefgh",
        )
        .await;
    assert_eq!(status, 409, "{}", String::from_utf8_lossy(&body));
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        value["files"],
        serde_json::json!([{ "index": 0, "received": 2 }])
    );
}

#[tokio::test]
async fn a_retried_batch_after_success_rewrites_nothing() {
    let h = harness().await;
    let (status, begun) = h.begin(&[("a.txt", 5), ("b.txt", 3)], &[]).await;
    assert_eq!(status, 200, "{begun}");
    let id = begun["uploadId"].as_str().unwrap().to_string();
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files=0,1"),
            &[],
            b"helloend",
        )
        .await;
    assert_eq!(status, 200);
    let staged = h.staging.path().join("web-uploads").join(&id);
    let before = std::fs::read(staged.join("a.txt")).unwrap();
    let (status, body) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files=0,1"),
            &[],
            b"helloend",
        )
        .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["files"][0]["received"], serde_json::json!(5));
    assert_eq!(std::fs::read(staged.join("a.txt")).unwrap(), before);
    assert_eq!(std::fs::read(staged.join("b.txt")).unwrap(), b"end");
}

#[tokio::test]
async fn a_batch_counts_as_one_request_on_the_transfer_limiter() {
    let h = harness().await;
    // Two transfer slots: begin uses one, the batch the other.
    let device = h.devices.list().into_iter().next().unwrap();
    for _ in 0..(super::super::transfers::TRANSFER_RATE_MAX_CALLS - 2) {
        assert!(h.transfers.rate.check(&device.id));
    }
    let (status, begun) = h.begin(&[("a.txt", 2)], &[]).await;
    assert_eq!(status, 200, "{begun}");
    let id = begun["uploadId"].as_str().unwrap().to_string();
    let (status, _) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}/batch?files=0"),
            &[],
            b"ab",
        )
        .await;
    assert_eq!(status, 200);
    // The next transfer request is too busy.
    let (status, body) = h
        .call(
            "PUT",
            &format!("/api/app/upload/{id}?file=0&offset=0"),
            &[],
            b"a",
        )
        .await;
    assert_eq!(status, 429, "{}", String::from_utf8_lossy(&body));
}

#[tokio::test]
async fn a_missing_session_is_refused_at_begin() {
    let h = harness().await;
    let body = serde_json::json!({
        "session": "not-a-session",
        "destDir": h.dest.path().to_string_lossy(),
        "workspace": { "kind": "local" },
        "files": [{ "path": "a.txt", "size": 1 }],
        "dirs": [],
    });
    let (status, _) = h
        .call(
            "POST",
            "/api/app/upload",
            &[],
            serde_json::to_vec(&body).unwrap().as_slice(),
        )
        .await;
    assert_eq!(status, 404);
}
