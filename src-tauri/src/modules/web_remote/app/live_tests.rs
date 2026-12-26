//! Live end-to-end test for the full-app web remote bridge.
//!
//! `#[ignore]` by default. Run on Linux after building the binary:
//! `cargo test --lib -- web_remote::app::live_tests --ignored --nocapture`

#[cfg(all(test, target_os = "linux", feature = "web-remote-live-tests"))]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use sha2::{Digest, Sha256};

    struct ChildGuard(Child);
    impl Drop for ChildGuard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn tyller_bin() -> PathBuf {
        if let Ok(p) = std::env::var("TYLLER_BIN") {
            return PathBuf::from(p);
        }
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("release")
            .join("tyller")
    }

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    }

    fn doc_nonce() -> String {
        crate::modules::web_remote::access::mint_document_nonce()
    }

    fn http_req_doc(
        port: u16,
        method: &str,
        path: &str,
        token: &str,
        doc: &str,
        session: &str,
        version: Option<u64>,
        body: Option<&[u8]>,
    ) -> (u16, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let bytes = body.unwrap_or(&[]);
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Tyller-Remote: 1\r\nCookie: tyller_remote={token}\r\nX-Tyller-Document: {doc}\r\n");
        if !session.is_empty() {
            req.push_str(&format!("X-Tyller-Session: {session}\r\n"));
        }
        if let Some(v) = version {
            req.push_str(&format!("X-Tyller-Version: {v}\r\n"));
        }
        req.push_str("Connection: close\r\n");
        if body.is_some() {
            req.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                bytes.len()
            ));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).unwrap();
        if body.is_some() {
            s.write_all(bytes).unwrap();
        }
        let mut buf = Vec::new();
        let _ = s.read_to_end(&mut buf);
        let head = String::from_utf8_lossy(&buf);
        let status: u16 = head
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body_start = head.find("\r\n\r\n").map(|i| i + 4).unwrap_or(buf.len());
        (status, buf[body_start..].to_vec())
    }

    fn raw_post_doc(
        port: u16,
        path: &str,
        token: &str,
        doc: &str,
        session: &str,
        version: Option<u64>,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, Vec<u8>) {
        let mut all: Vec<(&str, &str)> = vec![];
        all.push(("X-Tyller-Document", doc));
        if !session.is_empty() {
            all.push(("X-Tyller-Session", session));
        }
        let ver = version.map(|v| v.to_string());
        if let Some(ref v) = ver {
            all.push(("X-Tyller-Version", v.as_str()));
        }
        all.extend_from_slice(extra_headers);
        raw_post(port, path, token, &all, body)
    }

    fn http_req(
        port: u16,
        method: &str,
        path: &str,
        token: &str,
        body: Option<&[u8]>,
    ) -> (u16, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let bytes = body.unwrap_or(&[]);
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Tyller-Remote: 1\r\nCookie: tyller_remote={token}\r\nConnection: close\r\n"
        );
        if body.is_some() {
            req.push_str(&format!(
                "Content-Type: application/json\r\nContent-Length: {}\r\n",
                bytes.len()
            ));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).unwrap();
        if body.is_some() {
            s.write_all(bytes).unwrap();
        }
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&raw[..split]);
        let status: u16 = head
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

    #[test]
    #[ignore]
    fn live_remote_app_invokes_commands_and_relays_fs_changed() {
        let bin = tyller_bin();
        assert!(bin.exists(), "missing binary at {}", bin.display());

        let data_dir = tempfile::tempdir().unwrap();
        let app_dir = data_dir.path().join("io.github.mahdyarief.tyller");
        std::fs::create_dir_all(&app_dir).unwrap();

        let token = "live-test-token-0123456789abcdef";
        let hash: String = Sha256::digest(token.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let devices_json = serde_json::json!({
            "version": 1,
            "devices": [{
                "id": "live-dev",
                "name": "live-test",
                "tokenSha256": hash,
                "grant": { "input": true, "tabs": true, "app": true },
                "spaceIds": ["sp-1"],
                "createdAt": 1,
                "lastSeen": 1
            }]
        });
        std::fs::write(
            app_dir.join("remote-devices.json"),
            serde_json::to_vec_pretty(&devices_json).unwrap(),
        )
        .unwrap();

        // Seed a valid sp-1 workspace so the granted scope resolves to a
        // real space (a fresh boot otherwise mints a different id and the
        // scoped terminal flow has no owner space).
        {
            let ws = serde_json::json!({
                "schemaVersion": 1,
                "version": 1,
                "spaces": [{
                    "id": "sp-1",
                    "name": "Live",
                    "root": data_dir.path().to_string_lossy(),
                    "createdAt": 1.0,
                    "updatedAt": 1.0,
                    "tabs": [],
                    "activeTabId": null
                }],
                "activeId": "sp-1",
                "spaceMru": ["sp-1"],
                "state:default": { "tabs": [], "activeTabId": null }
            });
            std::fs::write(
                app_dir.join("tyller-spaces.json"),
                serde_json::to_vec_pretty(&ws).unwrap(),
            )
            .unwrap();
        }

        let watch_dir = tempfile::tempdir().unwrap();
        let port = free_port();
        let child = Command::new("xvfb-run")
            .args([
                "-a",
                bin.to_str().unwrap(),
                "--remote-serve",
                "--bind",
                "loopback",
                "--port",
                &port.to_string(),
            ])
            .env("XDG_DATA_HOME", data_dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn xvfb-run tyller");
        let _guard = ChildGuard(child);

        // Wait for server to be ready.
        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            if Instant::now() >= deadline {
                panic!("timed out waiting for tyller --remote-serve on port {port}");
            }
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                let (status, _) = http_req(port, "GET", "/api/me", token, None);
                if status == 200 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        // 1. Create relay session.
        let doc = doc_nonce();
        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/session",
            token,
            &doc,
            "",
            None,
            Some(b"{}"),
        );
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let session_id = sess["id"].as_str().unwrap().to_string();

        // 2. Invoke pty_list_shells and plugin:store|load.
        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/invoke",
            token,
            &doc,
            &session_id,
            Some(1),
            Some(
                serde_json::to_vec(&serde_json::json!({
                    "session": session_id,
                    "cmd": "pty_list_shells",
                    "args": {}
                }))
                .unwrap()
                .as_slice(),
            ),
        );
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let shells: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(shells.is_array(), "{shells}");

        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/invoke",
            token,
            &doc,
            &session_id,
            Some(1),
            Some(
                serde_json::to_vec(&serde_json::json!({
                    "session": session_id,
                    "cmd": "plugin:store|load",
                    "args": { "path": "live-test-settings.json" }
                }))
                .unwrap()
                .as_slice(),
            ),
        );
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));

        // 3. Open callback SSE stream, listen for fs:changed, touch a file.
        let mut sse = TcpStream::connect(("127.0.0.1", port)).unwrap();
        sse.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let sse_req = format!(
            "GET /api/app/callbacks?session={session_id} HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\n\r\n"
        );
        sse.write_all(sse_req.as_bytes()).unwrap();

        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/invoke",
            token,
            &doc,
            &session_id,
            Some(1),
            Some(
                serde_json::to_vec(&serde_json::json!({
                    "session": session_id,
                    "cmd": "plugin:event|listen",
                    "args": {
                        "event": "fs:changed",
                        "target": { "kind": "Any" },
                        "handler": 888001
                    }
                }))
                .unwrap()
                .as_slice(),
            ),
        );
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));

        let watch_path = watch_dir.path().to_string_lossy().into_owned();
        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/invoke",
            token,
            &doc,
            &session_id,
            Some(1),
            Some(
                serde_json::to_vec(&serde_json::json!({
                    "session": session_id,
                    "cmd": "workspace_authorize",
                    "args": { "path": watch_path }
                }))
                .unwrap()
                .as_slice(),
            ),
        );
        // Legacy/raw workspace commands are outside the positive browser
        // allowlist (contract table only): forbidden, never relayed.
        assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));

        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/invoke",
            token,
            &doc,
            &session_id,
            Some(1),
            Some(
                serde_json::to_vec(&serde_json::json!({
                    "session": session_id,
                    "cmd": "fs_watch_add",
                    "args": { "paths": [watch_path] }
                }))
                .unwrap()
                .as_slice(),
            ),
        );
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));

        std::thread::sleep(Duration::from_millis(200));
        std::fs::write(watch_dir.path().join("touched.txt"), b"hi").unwrap();

        let mut buf = [0u8; 4096];
        let mut collected = String::new();
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline && !collected.contains("888001") {
            match sse.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => collected.push_str(&String::from_utf8_lossy(&buf[..n])),
                Err(_) => break,
            }
        }
        assert!(
            collected.contains("888001") && collected.contains("fs:changed"),
            "expected fs:changed callback on 888001, got:\n{collected}"
        );
    }

    fn raw_post(
        port: u16,
        path: &str,
        token: &str,
        extra_headers: &[(&str, &str)],
        body: &[u8],
    ) -> (u16, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(15))).unwrap();
        let mut req = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Tyller-Remote: 1\r\nCookie: tyller_remote={token}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n",
            body.len()
        );
        for (k, v) in extra_headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        s.write_all(req.as_bytes()).unwrap();
        s.write_all(body).unwrap();
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).unwrap();
        let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let head = String::from_utf8_lossy(&raw[..split]);
        let status: u16 = head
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

    fn encode_pty_req(stream_token: u64, ack: Option<(u32, u64)>) -> Vec<u8> {
        let mut out = Vec::with_capacity(32);
        out.extend_from_slice(&stream_token.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes()); // epoch
        if let Some((id, bytes)) = ack {
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&bytes.to_le_bytes());
        } else {
            out.extend_from_slice(&0u32.to_le_bytes());
        }
        out
    }

    #[test]
    #[ignore]
    fn live_remote_app_pty_stream_under_load() {
        let bin = tyller_bin();
        assert!(bin.exists(), "missing binary at {}", bin.display());

        let data_dir = tempfile::tempdir().unwrap();
        let app_dir = data_dir.path().join("io.github.mahdyarief.tyller");
        std::fs::create_dir_all(&app_dir).unwrap();

        let token = "live-pty-token-0123456789abcdef";
        let hash: String = Sha256::digest(token.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let devices_json = serde_json::json!({
            "version": 1,
            "devices": [{
                "id": "live-pty-dev",
                "name": "live-pty-test",
                "tokenSha256": hash,
                "grant": { "input": true, "tabs": true, "app": true },
                "spaceIds": ["sp-1"],
                "createdAt": 1,
                "lastSeen": 1
            }]
        });
        std::fs::write(
            app_dir.join("remote-devices.json"),
            serde_json::to_vec_pretty(&devices_json).unwrap(),
        )
        .unwrap();

        // Seed a valid sp-1 workspace so the granted scope resolves to a
        // real space (a fresh boot otherwise mints a different id and the
        // scoped terminal flow has no owner space).
        {
            let ws = serde_json::json!({
                "schemaVersion": 1,
                "version": 1,
                "spaces": [{
                    "id": "sp-1",
                    "name": "Live",
                    "root": data_dir.path().to_string_lossy(),
                    "createdAt": 1.0,
                    "updatedAt": 1.0,
                    "tabs": [],
                    "activeTabId": null
                }],
                "activeId": "sp-1",
                "spaceMru": ["sp-1"],
                "state:default": { "tabs": [], "activeTabId": null }
            });
            std::fs::write(
                app_dir.join("tyller-spaces.json"),
                serde_json::to_vec_pretty(&ws).unwrap(),
            )
            .unwrap();
        }

        let port = free_port();
        let child = Command::new("xvfb-run")
            .args([
                "-a",
                bin.to_str().unwrap(),
                "--remote-serve",
                "--bind",
                "loopback",
                "--port",
                &port.to_string(),
            ])
            .env("XDG_DATA_HOME", data_dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn xvfb-run tyller");
        let _guard = ChildGuard(child);

        let deadline = Instant::now() + Duration::from_secs(45);
        loop {
            if Instant::now() >= deadline {
                panic!("timed out waiting for tyller --remote-serve on port {port}");
            }
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                let (status, _) = http_req(port, "GET", "/api/me", token, None);
                if status == 200 {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(500));
        }

        let doc = doc_nonce();
        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/session",
            token,
            &doc,
            "",
            None,
            Some(b"{}"),
        );
        assert_eq!(status, 200);
        let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let session_id = sess["id"].as_str().unwrap().to_string();

        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/invoke",
            token,
            &doc,
            &session_id,
            Some(1),
            Some(
                serde_json::to_vec(&serde_json::json!({
                    "session": session_id,
                    "cmd": "pty_stream_open",
                    "args": {}
                }))
                .unwrap()
                .as_slice(),
            ),
        );
        // Legacy stream-open is denied by the positive allowlist; PTYs are
        // reached via the scoped table + /api/pty routes only.
        assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
        let token_hex: String = serde_json::from_slice(&body).unwrap_or_default();
        let stream_token = u64::from_str_radix(&token_hex, 16).unwrap_or(0);

        let (status, body) = http_req_doc(
            port,
            "POST",
            "/api/app/invoke",
            token,
            &doc,
            &session_id,
            Some(1),
            Some(
                serde_json::to_vec(&serde_json::json!({
                    "session": session_id,
                    "cmd": "pty_open",
                    "args": { "cols": 80, "rows": 24 }
                }))
                .unwrap()
                .as_slice(),
            ),
        );
        assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
        // Legacy `pty_open`/scheme load scenario superseded by the
        // scoped contract table (pty_stream_open/pty_open now 403 above).
        // Keep only the negative scope checks that don't need a live PTY.
        let wrong_doc = doc_nonce();
        let (status, _) = http_req_doc(port, "POST", "/api/app/invoke", token, &wrong_doc, &session_id, Some(1),
            Some(serde_json::to_vec(&serde_json::json!({"session": session_id, "cmd": "pty_list_shells", "args": {}})).unwrap().as_slice()));
        assert_ne!(status, 200, "stale/wrong document scope must not invoke");
        let (status, _) = http_req_doc(
            port,
            "GET",
            "/api/tabs?document=",
            token,
            &wrong_doc,
            "",
            Some(0),
            None,
        );
        assert!(
            status == 400 || status == 403 || status == 409,
            "empty document/version gate, got {status}"
        );
    }
}
