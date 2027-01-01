use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use hyper::header::HOST;

use super::super::sessions::{RelayHost, SessionManager};
use super::*;

struct MockHost {
    calls: Mutex<Vec<(String, String)>>,
}

impl MockHost {
    fn new() -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
        }
    }
}

impl RelayHost for MockHost {
    fn open_relay<'a>(
        &'a self,
        _label: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async { Ok(()) })
    }

    fn close_relay(&self, _label: &str) {}

    fn invoke<'a>(
        &'a self,
        label: &'a str,
        cmd: &'a str,
        body: InvokeRequestBody,
        _headers: Vec<(String, String)>,
        _callback_id: u32,
        _error_id: u32,
    ) -> Pin<Box<dyn Future<Output = Result<InvokeResult, String>> + Send + 'a>> {
        let label = label.to_string();
        let cmd = cmd.to_string();
        Box::pin(async move {
            self.calls.lock().unwrap().push((label, cmd.clone()));
            match body {
                InvokeRequestBody::Raw(b) => Ok(InvokeResult::OkRaw(b)),
                InvokeRequestBody::Json(_) => {
                    if cmd == "pty_list_shells" {
                        Ok(InvokeResult::OkJson("[\"bash\"]".into()))
                    } else if cmd == "settings_update" || cmd == "settings_reset" {
                        Ok(InvokeResult::OkJson("null".into()))
                    } else {
                        Ok(InvokeResult::Err(serde_json::json!("boom")))
                    }
                }
            }
        })
    }
}

#[test]
fn every_web_command_is_relayed_or_excepted() {
    assert!(!RELAY_ALLOWLIST.contains(&"pty_paste_image"));
    assert_eq!(policy::class("pty_paste_image"), Some(CommandClass::Native));
    fn next_invoke(s: &str) -> Option<usize> {
        let a = s.find("invoke");
        let b = s.find("INVOKE");
        match (a, b) {
            (Some(x), Some(y)) => Some(x.min(y)),
            (Some(x), None) => Some(x),
            (None, Some(y)) => Some(y),
            (None, None) => None,
        }
    }
    use std::path::PathBuf;
    fn walk(dir: &PathBuf, out: &mut Vec<PathBuf>) {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p
                    .extension()
                    .map(|x| x == "ts" || x == "tsx")
                    .unwrap_or(false)
                {
                    out.push(p);
                }
            }
        }
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("web")
        .join("src");
    let mut files = Vec::new();
    walk(&root, &mut files);
    let mut cmds: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for f in &files {
        if let Ok(text) = std::fs::read_to_string(f) {
            // Extract invoked command names from both generated bindings
            // (__TAURI_INVOKE) and direct calls (invoke / invoke<T>).
            let mut search = text.as_str();
            while let Some(idx) = next_invoke(search) {
                let rest = &search[idx..];
                // Skip `invoke_key`, `invoke_enforces`, etc.
                let after_word = &rest["invoke".len()..];
                // optional generics: invoke<T>(...
                let trimmed = after_word.trim_start();
                let mut pos = after_word.len() - trimmed.len();
                if trimmed.starts_with('<') {
                    if let Some(end) = trimmed.find('>') {
                        pos += end + 1;
                    } else {
                        search = &search[idx + 6..];
                        continue;
                    }
                }
                let after_gen = &after_word[pos..].trim_start();
                if !after_gen.starts_with('(') {
                    search = &search[idx + 6..];
                    continue;
                }
                let after_paren = after_gen[1..].trim_start();
                // Only direct string-literal command names, not wrappers.
                if !after_paren.starts_with('"') {
                    search = &search[idx + 6..];
                    continue;
                }
                let after_q = &after_paren[1..];
                if let Some(q2) = after_q.find('"') {
                    let name = &after_q[..q2];
                    if !name.is_empty()
                        && name
                            .chars()
                            .all(|c| c == '_' || c.is_ascii_lowercase() || c.is_ascii_digit())
                    {
                        cmds.insert(name.to_string());
                    }
                }
                search = &search[idx + 6..];
            }
        }
    }
    assert!(!cmds.is_empty(), "no commands extracted");
    assert!(
        cmds.len() > 200,
        "too few commands extracted: {}",
        cmds.len()
    );
    // Closed (Native / secrets_get) exceptions with reasons.
    let exceptions: std::collections::BTreeSet<&str> = [
        "pty_native_tick",
        "pty_native_intent",
        "pty_native_input",
        "open_settings_window",
        "open_space_window",
        "focus_space_window",
        "window_backdrop_kind",
        "window_set_backdrop",
        "window_presentation_state",
        "fs_save_export",
        "fs_clipboard_paths",
        "workspace_pick_folder",
        // Desktop windows only: a page answers through control_page_turn.
        "control_frontend_ready",
        "control_respond",
        "updater_download_and_install",
        "workspace_boot",
        "workspace_close",
        "workspace_switch_environment",
        "remote_access_start",
        "remote_access_stop",
        "remote_device_update",
        "remote_device_revoke",
        "remote_devices_inventory",
        "remote_device_set_spaces",
        "remote_device_set_orchestration",
        "orchestration_settings_snapshot",
        "remote_report_ports",
        "remote_relay_push",
        // Binary-only framing decoded into the scoped coordinator_chat action.
        "coordinator_add_image",
        // Only the desktop reads the host clipboard.
        "pty_paste_image",
        "pty_save_image",
        "pty_write",
        "bench_config",
        "bench_exit",
        "bench_window",
    ]
    .into_iter()
    .collect();
    let scoped: std::collections::BTreeSet<&str> = super::super::scoped::SCOPED_COMMANDS
        .iter()
        .copied()
        .collect();
    let relay: std::collections::BTreeSet<&str> = RELAY_ALLOWLIST.iter().copied().collect();
    let mut missing = Vec::new();
    for cmd in &cmds {
        if exceptions.contains(cmd.as_str()) {
            continue;
        }
        if relay.contains(cmd.as_str()) || scoped.contains(cmd.as_str()) {
            continue;
        }
        missing.push(cmd.clone());
    }
    assert!(
        missing.is_empty(),
        "web commands not relayed/excepted: {}",
        missing.join(", ")
    );
}

#[derive(Clone)]
struct RootedAccess(
    std::vec::Vec<std::path::PathBuf>,
    std::vec::Vec<(String, String)>,
);
impl crate::modules::web_remote::access::AccessProvider for RootedAccess {
    fn current(&self, _s: &crate::modules::web_remote::access::AccessScope) -> bool {
        true
    }
    fn snapshot(
        &self,
        _s: &crate::modules::web_remote::access::AccessScope,
    ) -> Result<
        crate::modules::web_remote::tabs::TabSnapshot,
        crate::modules::web_remote::access::AccessError,
    > {
        Ok(crate::modules::web_remote::tabs::TabSnapshot {
            version: 1,
            tabs: vec![],
        })
    }
    fn authorize_pty(
        &self,
        _s: &crate::modules::web_remote::access::AccessScope,
        _p: u32,
    ) -> Result<(), crate::modules::web_remote::access::AccessError> {
        Ok(())
    }
    fn granted_space_roots(
        &self,
        _scope: &crate::modules::web_remote::access::AccessScope,
    ) -> std::vec::Vec<std::path::PathBuf> {
        self.0.clone()
    }
    fn granted_ssh_space_roots(
        &self,
        _scope: &crate::modules::web_remote::access::AccessScope,
    ) -> std::vec::Vec<(String, String)> {
        self.1.clone()
    }
}

#[test]
fn a_browser_follows_ssh_state_and_payload_free_worktree_refresh() {
    let ask = |cmd: &str, event: &str| {
        is_browser_event(
            cmd,
            &InvokeRequestBody::Json(serde_json::json!({ "event": event })),
        )
    };
    assert!(ask("plugin:event|listen", "remote://state"));
    assert!(ask("plugin:event|unlisten", "remote://state"));
    assert!(!ask("plugin:event|emit", "remote://state"));
    assert!(ask("plugin:event|listen", "tyller:worktree-changed"));
    assert!(ask("plugin:event|unlisten", "tyller:worktree-changed"));
    assert!(!ask("plugin:event|emit", "tyller:worktree-changed"));
    assert!(!ask("plugin:event|listen", "fs:changed"));
    assert!(!is_browser_event(
        "plugin:event|listen",
        &InvokeRequestBody::Json(serde_json::json!({}))
    ));
}

#[test]
fn every_relayed_command_is_classified_and_never_native() {
    for cmd in RELAY_ALLOWLIST {
        let class = super::super::policy::class(cmd);
        assert!(class.is_some(), "{cmd} has no policy class");
        assert_ne!(
            class,
            Some(super::super::policy::CommandClass::Native),
            "{cmd} is native-only"
        );
    }
    for cmd in [
        "secrets_get",
        "secrets_get_all",
        "remote_access_start",
        "remote_device_revoke",
    ] {
        assert!(!RELAY_ALLOWLIST.contains(&cmd), "{cmd} must not be relayed");
    }
    for cmd in super::super::policy::BUILTIN_ASSISTANT_COMMANDS {
        assert!(!RELAY_ALLOWLIST.contains(cmd), "{cmd} must not be relayed");
        assert!(
            !super::super::scoped::SCOPED_COMMANDS.contains(cmd),
            "{cmd} must not be scoped"
        );
    }
    for cmd in [
        "settings_update",
        "palette_query",
        "explorer_create",
        "fs_save_editor_file",
    ] {
        assert!(
            RELAY_ALLOWLIST.contains(&cmd),
            "{cmd} is part of /app/ parity"
        );
    }
}

#[test]
fn loopback_comes_from_the_peer_address_never_the_host_header() {
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    let tailnet = IpAddr::V4(Ipv4Addr::new(100, 84, 56, 62));
    assert_eq!(transport_from(false, Some(tailnet)), Transport::PlainRemote);
    assert_eq!(transport_from(false, None), Transport::PlainRemote);
    assert_eq!(
        transport_from(false, Some(IpAddr::V4(Ipv4Addr::LOCALHOST))),
        Transport::Loopback
    );
    assert_eq!(
        transport_from(false, Some(IpAddr::V6(Ipv6Addr::LOCALHOST))),
        Transport::Loopback
    );
    // ::ffff:127.0.0.1, as a dual-stack listener reports it.
    assert_eq!(
        transport_from(
            false,
            Some(IpAddr::V6(Ipv4Addr::LOCALHOST.to_ipv6_mapped()))
        ),
        Transport::Loopback
    );
    assert_eq!(transport_from(true, Some(tailnet)), Transport::Https);

    // A tailnet peer naming 127.0.0.1 in Host stays remote.
    let request = Request::builder()
        .header(HOST, "127.0.0.1:18761")
        .extension(PeerAddr(std::net::SocketAddr::new(tailnet, 50000)))
        .body(())
        .unwrap();
    let peer = request.extensions().get::<PeerAddr>().map(|p| p.0.ip());
    assert_eq!(transport_from(false, peer), Transport::PlainRemote);
}

#[tokio::test]
async fn invoke_enforces_grant_policy_and_forwards_json_and_raw() {
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::watch;

    use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
    use crate::modules::web_remote::http_rules::HostPolicy;
    use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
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

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let devices = Arc::new(DeviceStore::memory());
    let (info, token) = devices.add("browser");
    let host = Arc::new(MockHost::new());
    let relay = Arc::new(SessionManager::new(host.clone()));
    let sessions = relay.clone();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let documents = Arc::new(crate::modules::web_remote::access::DocumentRegistry::default());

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
        rate_limit: None,
        transfers: None,
        access: Arc::new(AllowAllAccess),
        documents: documents.clone(),
        qa_pairing_code: None,
        qa_space_ids: Default::default(),
    };
    tokio::spawn(accept_loop(listener, deps, stop_rx));

    let client = reqwest_free_post(port, &token);
    let _ = &client;

    // No app grant -> 403
    let (status, _) = client("/api/app/session", &[], b"{}").await;
    assert_eq!(status, 403);

    // Grant app -> 200
    assert!(devices.update(
        &info.id,
        Grant {
            input: false,
            tabs: false,
            app: true,
        }
    ));
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let epoch = devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    assert!(documents.bind(&doc, &info.id, epoch));
    let (status, body) = client(
        "/api/app/session",
        &[("x-tyller-document", doc.as_str())],
        b"{}",
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let session_id = sess["id"].as_str().unwrap().to_string();
    let tab = sess["tab"].as_str().unwrap().to_string();
    assert_eq!(sess["label"], format!("remote-{}-{tab}", info.id), "{sess}");
    assert_eq!(sess["grantEpoch"], epoch.to_string());
    assert_eq!(sess["headless"], serde_json::json!(false), "{sess}");
    assert!(sess["deviceName"].is_string(), "{sess}");

    // Native command -> 403
    let native_body = serde_json::json!({
        "session": session_id,
        "cmd": "open_settings_window",
        "args": {}
    });
    let (status, _) = client(
        "/api/app/invoke",
        &[("x-tyller-document", doc.as_str())],
        serde_json::to_vec(&native_body).unwrap().as_slice(),
    )
    .await;
    assert_eq!(status, 403);

    // Allowed JSON command -> 200
    let ok_body = serde_json::json!({
        "session": session_id,
        "cmd": "pty_list_shells",
        "args": {}
    });
    let (status, body) = client(
        "/api/app/invoke",
        &[("x-tyller-document", doc.as_str())],
        serde_json::to_vec(&ok_body).unwrap().as_slice(),
    )
    .await;
    assert_eq!(status, 200);
    assert_eq!(body, b"[\"bash\"]");

    // App on carries Type and Tabs, so this device may change agent commands.
    for (cmd, args) in [
        (
            "settings_update",
            serde_json::json!({"patch": {"cliAgents": {"stored": null}}}),
        ),
        (
            "settings_update",
            serde_json::json!({"patch": {"showHidden": true, "agentLaunchCommands": {}}}),
        ),
        (
            "settings_reset",
            serde_json::json!({"keys": ["showHidden", "cliAgents"]}),
        ),
    ] {
        let save = serde_json::json!({"session": session_id, "cmd": cmd, "args": args});
        let (status, _) = client(
            "/api/app/invoke",
            &[("x-tyller-document", doc.as_str())],
            serde_json::to_vec(&save).unwrap().as_slice(),
        )
        .await;
        assert_eq!(status, 200, "{save}");
    }
    assert!(!changes_agent_commands(
        "settings_update",
        &InvokeRequestBody::Json(serde_json::json!({"patch": {"showHidden": true}}))
    ));

    // Error response -> 400
    let err_body = serde_json::json!({
        "session": session_id,
        "cmd": "pty_diagnostics",
        "args": {}
    });
    let (status, body) = client(
        "/api/app/invoke",
        &[("x-tyller-document", doc.as_str())],
        serde_json::to_vec(&err_body).unwrap().as_slice(),
    )
    .await;
    assert_eq!(status, 400);
    assert_eq!(body, b"\"boom\"");

    // Raw relay and arbitrary chat actions remain forbidden.
    for raw_cmd in [
        "coordinator_chat",
        "pty_list_shells",
        "sys_resource_usage",
        "fs_read_dir",
    ] {
        let (status, _) = client(
            "/api/app/invoke",
            &[
                ("x-tyller-document", doc.as_str()),
                ("X-Tyller-Session", &session_id),
                ("X-Tyller-Cmd", raw_cmd),
            ],
            b"\x01\x02\x03",
        )
        .await;
        assert_eq!(status, 403, "raw {raw_cmd} must be 403");
    }

    // Raw filesystem command -> positive allowlist deny (403)
    let (status, _) = client(
        "/api/app/invoke",
        &[
            ("x-tyller-document", doc.as_str()),
            ("X-Tyller-Session", &session_id),
            ("X-Tyller-Cmd", "fs_write_file"),
        ],
        b"\x01\x02\x03",
    )
    .await;
    assert_eq!(status, 403);

    // The tab id comes back on a reload; a second tab gets its own.
    let reload = serde_json::json!({ "tab": tab });
    let (status, body) = client(
        "/api/app/session",
        &[("x-tyller-document", doc.as_str())],
        serde_json::to_vec(&reload).unwrap().as_slice(),
    )
    .await;
    assert_eq!(status, 200);
    let reloaded: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(reloaded["tab"], serde_json::json!(tab));
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let epoch = devices
        .authenticate(&token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    assert!(documents.bind(&doc, &info.id, epoch));
    let (status, body) = client(
        "/api/app/session",
        &[("x-tyller-document", doc.as_str())],
        b"{}",
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let second: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_ne!(second["tab"], serde_json::json!(tab));

    // Both tabs stream: over plain HTTP a third is refused with 409.
    let _a = sessions
        .subscribe(reloaded["id"].as_str().unwrap(), &info.id, None)
        .unwrap();
    let _b = sessions
        .subscribe(second["id"].as_str().unwrap(), &info.id, None)
        .unwrap();
    let (status, body) = client(
        "/api/app/session",
        &[("x-tyller-document", doc.as_str())],
        b"{}",
    )
    .await;
    assert_eq!(status, 409, "{}", String::from_utf8_lossy(&body));
}

#[tokio::test]
async fn agent_settings_need_full_access_from_the_current_device_grant() {
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::watch;

    use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
    use crate::modules::web_remote::http_rules::HostPolicy;
    use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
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

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let devices = Arc::new(DeviceStore::memory());
    let host = Arc::new(MockHost::new());
    let relay = Arc::new(SessionManager::new(host.clone()));
    let (_stop_tx, stop_rx) = watch::channel(false);
    let documents = Arc::new(crate::modules::web_remote::access::DocumentRegistry::default());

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
        rate_limit: None,
        transfers: None,
        access: Arc::new(AllowAllAccess),
        documents: documents.clone(),
        qa_pairing_code: None,
        qa_space_ids: Default::default(),
    };
    tokio::spawn(accept_loop(listener, deps, stop_rx));

    async fn open_session(
        port: u16,
        devices: &DeviceStore,
        documents: &crate::modules::web_remote::access::DocumentRegistry,
        device_id: &str,
        token: &str,
    ) -> (String, String) {
        let doc = crate::modules::web_remote::access::mint_document_nonce();
        let epoch = devices
            .authenticate(token)
            .map(|c| c.grant_epoch)
            .unwrap_or(0);
        assert!(documents.bind(&doc, device_id, epoch));
        let client = reqwest_free_post(port, token);
        let (status, body) = client(
            "/api/app/session",
            &[("x-tyller-document", doc.as_str())],
            b"{}",
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
        (doc, sess["id"].as_str().unwrap().to_string())
    }

    async fn invoke(
        port: u16,
        token: &str,
        doc: &str,
        session: &str,
        cmd: &str,
        args: serde_json::Value,
    ) -> (u16, Vec<u8>) {
        let client = reqwest_free_post(port, token);
        let body = serde_json::json!({"session": session, "cmd": cmd, "args": args});
        client(
            "/api/app/invoke",
            &[("x-tyller-document", doc)],
            serde_json::to_vec(&body).unwrap().as_slice(),
        )
        .await
    }

    let agent_requests = || -> Vec<(&'static str, serde_json::Value)> {
        vec![
            (
                "settings_update",
                serde_json::json!({"patch": {"cliAgents": {"stored": {"workers": "ask", "overrides": {"codex": {"arguments": "--search", "interactive": "auto"}}}}}}),
            ),
            (
                "settings_update",
                serde_json::json!({"patch": {"agentLaunchCommands": {}}}),
            ),
            ("settings_reset", serde_json::json!({"keys": ["cliAgents"]})),
            (
                "settings_reset",
                serde_json::json!({"keys": ["agentLaunchCommands"]}),
            ),
        ]
    };

    let (full, full_token) = devices.add_with_grant("full", Grant::ALL);
    let (doc, session) = open_session(port, &devices, &documents, &full.id, &full_token).await;
    for (cmd, args) in agent_requests() {
        let (status, body) = invoke(port, &full_token, &doc, &session, cmd, args).await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    }
    let (status, body) = invoke(
        port,
        &full_token,
        &doc,
        &session,
        "settings_update",
        serde_json::json!({"patch": {"showHidden": true}}),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));

    // App on carries Type and Tabs: {app:true, input:false} from an old
    // page is full access.
    let (no_input, no_input_token) = devices.add_with_grant(
        "no-input",
        Grant {
            input: false,
            ..Grant::ALL
        },
    );
    let (no_tabs, no_tabs_token) = devices.add_with_grant(
        "no-tabs",
        Grant {
            tabs: false,
            ..Grant::ALL
        },
    );
    for (id, token) in [(no_input.id, no_input_token), (no_tabs.id, no_tabs_token)] {
        let (doc, session) = open_session(port, &devices, &documents, &id, &token).await;
        for (cmd, args) in agent_requests() {
            let (status, body) = invoke(port, &token, &doc, &session, cmd, args).await;
            assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        }
    }

    // Lowering the grant to input and tabs while the browser's session is
    // open is refused at the next request.
    assert!(devices.update(
        &full.id,
        Grant {
            input: true,
            tabs: true,
            app: false
        }
    ));
    let (status, body) = invoke(
        port,
        &full_token,
        &doc,
        &session,
        "settings_update",
        serde_json::json!({"patch": {"cliAgents": {"stored": {"workers": "ask", "overrides": {"codex": {"arguments": "--search", "interactive": "auto"}}}}}}),
    )
    .await;
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
    assert!(
        String::from_utf8_lossy(&body).contains("may not use the app"),
        "{}",
        String::from_utf8_lossy(&body)
    );
}

#[tokio::test]
async fn invoke_rereads_device_grant_after_body_arrives() {
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::watch;

    use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
    use crate::modules::web_remote::http_rules::HostPolicy;
    use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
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

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let devices = Arc::new(DeviceStore::memory());
    let host = Arc::new(MockHost::new());
    let relay = Arc::new(SessionManager::new(host.clone()));
    let (_stop_tx, stop_rx) = watch::channel(false);
    let documents = Arc::new(crate::modules::web_remote::access::DocumentRegistry::default());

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
        rate_limit: None,
        transfers: None,
        access: Arc::new(AllowAllAccess),
        documents: documents.clone(),
        qa_pairing_code: None,
        qa_space_ids: Default::default(),
    };
    tokio::spawn(accept_loop(listener, deps, stop_rx));

    let (full, full_token) = devices.add_with_grant("full", Grant::ALL);
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    let epoch = devices
        .authenticate(&full_token)
        .map(|c| c.grant_epoch)
        .unwrap_or(0);
    assert!(documents.bind(&doc, &full.id, epoch));
    let client = reqwest_free_post(port, &full_token);
    let (status, body) = client(
        "/api/app/session",
        &[("x-tyller-document", doc.as_str())],
        b"{}",
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let session: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let session_id = session["id"].as_str().unwrap().to_string();

    let payload = serde_json::json!({
        "session": session_id,
        "cmd": "settings_update",
        "args": {"patch": {"cliAgents": {"stored": null}}}
    });
    let payload = serde_json::to_vec(&payload).unwrap();
    let split = payload.len() / 2;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    let head = format!(
        "POST /api/app/invoke HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Tyller-Remote: 1\r\nCookie: tyller_remote={full_token}\r\nContent-Length: {}\r\nConnection: close\r\nx-tyller-document: {doc}\r\n\r\n",
        payload.len()
    );
    stream.write_all(head.as_bytes()).await.unwrap();
    stream.write_all(&payload[..split]).await.unwrap();
    stream.flush().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;

    assert!(devices.update(
        &full.id,
        Grant {
            input: true,
            tabs: true,
            app: false
        }
    ));
    stream.write_all(&payload[split..]).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let resp_head = String::from_utf8_lossy(&raw[..end]);
    let status: u16 = resp_head
        .lines()
        .next()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let resp_body = &raw[end + 4..];
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(resp_body));
    assert!(
        String::from_utf8_lossy(resp_body).contains("may not use the app"),
        "{}",
        String::from_utf8_lossy(resp_body)
    );
    assert!(
        host.calls.lock().unwrap().is_empty(),
        "host must not be called: {:?}",
        host.calls.lock().unwrap()
    );
}

/// Answers with one refusal, as the host does before and after its boot.
struct RefusingAccess(&'static str);
impl crate::modules::web_remote::access::AccessProvider for RefusingAccess {
    fn current(&self, _s: &crate::modules::web_remote::access::AccessScope) -> bool {
        false
    }
    fn refusal(
        &self,
        _s: &crate::modules::web_remote::access::AccessScope,
    ) -> Option<crate::modules::web_remote::access::AccessError> {
        Some(crate::modules::web_remote::access::AccessError::new(
            self.0, "refused",
        ))
    }
    fn snapshot(
        &self,
        _s: &crate::modules::web_remote::access::AccessScope,
    ) -> Result<
        crate::modules::web_remote::tabs::TabSnapshot,
        crate::modules::web_remote::access::AccessError,
    > {
        unreachable!()
    }
    fn authorize_pty(
        &self,
        _s: &crate::modules::web_remote::access::AccessScope,
        _p: u32,
    ) -> Result<(), crate::modules::web_remote::access::AccessError> {
        unreachable!()
    }
}

#[tokio::test]
async fn a_host_still_loading_its_spaces_does_not_say_unassigned() {
    use crate::modules::web_remote::devices::Grant;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    for (code, status, assigned) in [
        ("workspace_unavailable", 503, true),
        ("unassigned", 403, false),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut deps = crate::modules::web_remote::server::tests::deps(port);
        deps.relay = Some(Arc::new(SessionManager::new(Arc::new(MockHost::new()))));
        deps.access = Arc::new(RefusingAccess(code));
        let (_, token) = deps.devices.add_with_grant("browser", Grant::ALL);
        let (_stop, stopped) = tokio::sync::watch::channel(false);
        tokio::spawn(crate::modules::web_remote::server::accept_loop(
            listener, deps, stopped,
        ));

        let (got, body) = reqwest_free_post(port, &token)("/api/app/session", &[], b"{}").await;
        let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((got, body["code"].as_str()), (status, Some(code)));

        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let head = format!("GET /api/me HTTP/1.1\r\nHost: localhost:{port}\r\nCookie: tyller_remote={token}\r\nConnection: close\r\n\r\n");
        stream.write_all(head.as_bytes()).await.unwrap();
        let mut me = String::new();
        stream.read_to_string(&mut me).await.unwrap();
        assert!(
            me.contains(&format!("\"assigned\":{assigned}")),
            "{code}: {me}"
        );
    }
}

#[tokio::test]
async fn a_full_browser_manages_paired_devices_within_its_own_scope() {
    use std::sync::atomic::AtomicUsize;
    use tokio::sync::watch;

    use crate::modules::web_remote::devices::{DeviceStore, Grant, OrchestrationGrant, Pairing};
    use crate::modules::web_remote::http_rules::HostPolicy;
    use crate::modules::web_remote::server::{accept_loop, Assets, TabEvents};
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

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let devices = Arc::new(DeviceStore::memory());
    let host = Arc::new(MockHost::new());
    let relay = Arc::new(SessionManager::new(host.clone()));
    let sessions_relay = relay.clone();
    let (_stop_tx, stop_rx) = watch::channel(false);
    let documents = Arc::new(crate::modules::web_remote::access::DocumentRegistry::default());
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
        rate_limit: None,
        transfers: None,
        access: Arc::new(AllowAllAccess),
        documents: documents.clone(),
        qa_pairing_code: None,
        qa_space_ids: Default::default(),
    };
    tokio::spawn(accept_loop(listener, deps, stop_rx));

    async fn open_session(
        port: u16,
        devices: &DeviceStore,
        documents: &crate::modules::web_remote::access::DocumentRegistry,
        device_id: &str,
        token: &str,
    ) -> (String, String) {
        let doc = crate::modules::web_remote::access::mint_document_nonce();
        let epoch = devices
            .authenticate(token)
            .map(|c| c.grant_epoch)
            .unwrap_or(0);
        assert!(documents.bind(&doc, device_id, epoch));
        let client = reqwest_free_post(port, token);
        let (status, body) = client(
            "/api/app/session",
            &[("x-tyller-document", doc.as_str())],
            b"{}",
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
        (doc, sess["id"].as_str().unwrap().to_string())
    }

    async fn invoke(
        port: u16,
        token: &str,
        doc: &str,
        session: &str,
        cmd: &str,
        args: serde_json::Value,
    ) -> (u16, Vec<u8>) {
        let client = reqwest_free_post(port, token);
        let body = serde_json::json!({"session": session, "cmd": cmd, "args": args});
        client(
            "/api/app/invoke",
            &[("x-tyller-document", doc)],
            serde_json::to_vec(&body).unwrap().as_slice(),
        )
        .await
    }

    let spaces_s1: std::collections::BTreeSet<String> = ["s1".to_string()].into_iter().collect();
    let (caller, caller_token) =
        devices.add_with_grant_and_spaces("full", Grant::ALL, spaces_s1.clone());
    let (doc, session) = open_session(port, &devices, &documents, &caller.id, &caller_token).await;

    let (other, _other_token) =
        devices.add_with_grant_and_spaces("other", Grant::ALL, spaces_s1.clone());
    let (target, _target_token) =
        devices.add_with_grant_and_spaces("target", Grant::default(), spaces_s1.clone());
    let hidden: std::collections::BTreeSet<String> = ["s1".to_string(), "hidden".to_string()]
        .into_iter()
        .collect();
    let (hidden_target, hidden_token) =
        devices.add_with_grant_and_spaces("hidden", Grant::ALL, hidden);

    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_devices_inventory",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let rows: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let hidden_row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == hidden_target.id.as_str())
        .unwrap();
    assert_eq!(hidden_row["spaceIds"], serde_json::json!(["s1"]));
    assert!(!String::from_utf8_lossy(&body).contains("token"));

    // A device without App gets 403 for all five.
    let five = [
        ("remote_devices_inventory", serde_json::json!({})),
        (
            "remote_device_update",
            serde_json::json!({"id": target.id, "expectedEpoch": 1, "grant": {"input": true, "tabs": true, "app": true}}),
        ),
        ("remote_device_revoke", serde_json::json!({"id": target.id})),
        (
            "remote_device_set_spaces",
            serde_json::json!({"id": target.id, "expectedEpoch": 1, "spaceIds": ["s1"]}),
        ),
        (
            "remote_device_set_orchestration",
            serde_json::json!({"id": target.id, "expectedEpoch": 1, "spaceId": "s1", "grant": {"view": true}}),
        ),
    ];
    for grant in [
        Grant {
            input: false,
            tabs: true,
            app: false,
        },
        Grant {
            input: true,
            tabs: false,
            app: false,
        },
        Grant {
            input: true,
            tabs: true,
            app: false,
        },
    ] {
        let (weak, weak_token) =
            devices.add_with_grant_and_spaces("weak", grant, spaces_s1.clone());
        let (weak_doc, weak_session) = if grant.app {
            open_session(port, &devices, &documents, &weak.id, &weak_token).await
        } else {
            (doc.clone(), session.clone())
        };
        for (cmd, args) in &five {
            let (status, body) = invoke(
                port,
                &weak_token,
                &weak_doc,
                &weak_session,
                cmd,
                args.clone(),
            )
            .await;
            assert_eq!(status, 403, "{cmd}: {}", String::from_utf8_lossy(&body));
        }
        sessions_relay.close_for_device(&weak.id);
    }

    // Self as target is refused for each write.
    for (cmd, args) in [
        (
            "remote_device_update",
            serde_json::json!({"id": caller.id, "expectedEpoch": 1, "grant": {"input": false, "tabs": false, "app": false}}),
        ),
        ("remote_device_revoke", serde_json::json!({"id": caller.id})),
        (
            "remote_device_set_spaces",
            serde_json::json!({"id": caller.id, "expectedEpoch": 1, "spaceIds": ["s1"]}),
        ),
        (
            "remote_device_set_orchestration",
            serde_json::json!({"id": caller.id, "expectedEpoch": 1, "spaceId": "s1", "grant": {}}),
        ),
    ] {
        let (status, body) = invoke(port, &caller_token, &doc, &session, cmd, args).await;
        assert_eq!(status, 403, "{cmd}: {}", String::from_utf8_lossy(&body));
    }

    // Lower, raise and delete another device.
    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_device_update",
        serde_json::json!({"id": other.id, "expectedEpoch": 1, "grant": {"input": true, "tabs": false, "app": false}}),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_device_update",
        serde_json::json!({"id": other.id, "expectedEpoch": 2, "grant": {"input": true, "tabs": true, "app": true}}),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_device_revoke",
        serde_json::json!({"id": other.id}),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert!(!devices.contains(&other.id));

    // A Space the caller lacks is refused; a hidden Space survives.
    let target_epoch = devices
        .inventory()
        .into_iter()
        .find(|row| row.id == hidden_target.id)
        .unwrap()
        .grant_epoch;
    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_device_set_spaces",
        serde_json::json!({"id": hidden_target.id, "expectedEpoch": target_epoch, "spaceIds": ["s1", "s2"]}),
    )
    .await;
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_device_set_spaces",
        serde_json::json!({"id": hidden_target.id, "expectedEpoch": target_epoch, "spaceIds": ["s1"]}),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    assert!(devices
        .authenticate(&hidden_token)
        .unwrap()
        .space_ids
        .contains("hidden"));

    // Explicit orchestration above the caller's ceiling is refused.
    let caller_epoch = devices.authenticate(&caller_token).unwrap().grant_epoch;
    devices
        .set_orchestration_grant(
            &caller.id,
            caller_epoch,
            "s1",
            OrchestrationGrant::default(),
        )
        .unwrap();
    let caller_epoch = devices.authenticate(&caller_token).unwrap().grant_epoch;
    documents.invalidate_device(&caller.id);
    sessions_relay.close_for_device(&caller.id);
    let doc = crate::modules::web_remote::access::mint_document_nonce();
    assert!(documents.bind(&doc, &caller.id, caller_epoch));
    let client = reqwest_free_post(port, &caller_token);
    let (status, body) = client(
        "/api/app/session",
        &[("x-tyller-document", doc.as_str())],
        b"{}",
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let sess: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let session = sess["id"].as_str().unwrap().to_string();
    let target_epoch = devices
        .inventory()
        .into_iter()
        .find(|row| row.id == target.id)
        .unwrap()
        .grant_epoch;
    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_device_set_orchestration",
        serde_json::json!({"id": target.id, "expectedEpoch": target_epoch, "spaceId": "s1", "grant": {"view": true}}),
    )
    .await;
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));

    // Raising to Grant::ALL is capped where the caller is explicitly off.
    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_device_update",
        serde_json::json!({"id": target.id, "expectedEpoch": target_epoch, "grant": {"input": true, "tabs": true, "app": true}}),
    )
    .await;
    assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
    let row = devices
        .inventory()
        .into_iter()
        .find(|row| row.id == target.id)
        .unwrap();
    assert_eq!(
        devices.orchestration_grant(&target.id, row.grant_epoch, "s1"),
        Some(OrchestrationGrant::default())
    );

    // A grant lowered during the session is refused on the next request.
    assert!(devices.update(
        &caller.id,
        Grant {
            input: true,
            tabs: true,
            app: false
        }
    ));
    let (status, body) = invoke(
        port,
        &caller_token,
        &doc,
        &session,
        "remote_devices_inventory",
        serde_json::json!({}),
    )
    .await;
    assert_eq!(status, 403, "{}", String::from_utf8_lossy(&body));
}

type PostFuture = Pin<Box<dyn Future<Output = (u16, Vec<u8>)> + Send>>;

fn reqwest_free_post(
    port: u16,
    token: &str,
) -> impl Fn(&str, &[(&str, &str)], &[u8]) -> PostFuture {
    let token = token.to_string();
    move |path: &str, extra: &[(&str, &str)], body: &[u8]| {
        let path = path.to_string();
        let extra: Vec<(String, String)> = extra
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let body = body.to_vec();
        let token = token.clone();
        Box::pin(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .unwrap();
            let mut req = format!(
                "POST {path} HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: http://localhost:{port}\r\nX-Tyller-Remote: 1\r\nCookie: tyller_remote={token}\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for (k, v) in extra {
                req.push_str(&format!("{k}: {v}\r\n"));
            }
            req.push_str("\r\n");
            stream.write_all(req.as_bytes()).await.unwrap();
            stream.write_all(&body).await.unwrap();
            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).await.unwrap();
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
        })
    }
}

#[test]
fn invoke_permission_accepts_inside_and_rejects_outside() {
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let access = RootedAccess(vec![root.clone()], vec![]);
    let scope = crate::modules::web_remote::access::AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "s".into(),
        document_id: "d".into(),
        grant_epoch: 1,
        space_ids: Default::default(),
    };
    let inside = root.join("file.txt");
    std::fs::write(&inside, b"x").unwrap();
    let args = serde_json::json!({"root": inside.to_str().unwrap()});
    assert!(check_invoke_permission(&access, &scope, "lsp_spawn", &args).is_ok());

    let outside = std::env::temp_dir().join("outside.txt");
    std::fs::write(&outside, b"x").unwrap();
    let args = serde_json::json!({"root": outside.to_str().unwrap()});
    assert!(check_invoke_permission(&access, &scope, "lsp_spawn", &args).is_err());
    let _ = std::fs::remove_file(outside);
}

#[test]
fn invoke_permission_rejects_without_root_and_missing_args() {
    let access = RootedAccess(vec![], vec![]);
    let scope = crate::modules::web_remote::access::AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "s".into(),
        document_id: "d".into(),
        grant_epoch: 1,
        space_ids: Default::default(),
    };
    let args = serde_json::json!({"root": "/tmp/x"});
    assert!(check_invoke_permission(&access, &scope, "lsp_spawn", &args).is_err());
    let args = serde_json::json!({});
    assert!(check_invoke_permission(&access, &scope, "lsp_spawn", &args).is_err());
}

#[test]
fn invoke_permission_ssh_root_and_traversal() {
    let access = RootedAccess(vec![], vec![("host".into(), "/srv/app".into())]);
    let scope = crate::modules::web_remote::access::AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "s".into(),
        document_id: "d".into(),
        grant_epoch: 1,
        space_ids: Default::default(),
    };
    let args = serde_json::json!({"paths": ["/srv/app/file.txt"], "workspace": {"kind":"ssh","host":"host"}});
    assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_ok());

    let args = serde_json::json!({"paths": ["/srv/app2/file.txt"], "workspace": {"kind":"ssh","host":"host"}});
    assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());

    let args = serde_json::json!({"paths": ["/srv/app/../secret"], "workspace": {"kind":"ssh","host":"host"}});
    assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());

    let args = serde_json::json!({"paths": [42], "workspace": {"kind":"ssh","host":"host"}});
    assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());

    let args = serde_json::json!({"paths": ["/srv/app/file.txt"], "workspace": {"kind":"ssh","host":"other"}});
    assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());

    let args = serde_json::json!({"paths": ["/srv/app/file.txt"], "workspace": "not json"});
    assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());
}

#[test]
fn invoke_permission_local_text_ssh_still_checked() {
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let access = RootedAccess(vec![root.clone()], vec![]);
    let scope = crate::modules::web_remote::access::AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "s".into(),
        document_id: "d".into(),
        grant_epoch: 1,
        space_ids: Default::default(),
    };
    // workspace contains text "Ssh" but is local object -> treated as local, path must be in roots
    let outside = std::env::temp_dir().join("outside2.txt");
    std::fs::write(&outside, b"x").unwrap();
    let args = serde_json::json!({"paths": [outside.to_str().unwrap()], "workspace": {"kind":"local","note":"Ssh"}});
    assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_err());
    let _ = std::fs::remove_file(outside);
}

#[test]
fn invoke_permission_null_workspace_is_local() {
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let inside = root.join("f.txt");
    std::fs::write(&inside, b"x").unwrap();
    let access = RootedAccess(vec![root], vec![]);
    let scope = crate::modules::web_remote::access::AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "s".into(),
        document_id: "d".into(),
        grant_epoch: 1,
        space_ids: Default::default(),
    };
    let args = serde_json::json!({"paths": [inside.to_str().unwrap()], "workspace": null});
    assert!(check_invoke_permission(&access, &scope, "fs_download_grant", &args).is_ok());

    let outside_dir = tempfile::tempdir().unwrap();
    let outside = outside_dir.path().join("outside.txt");
    std::fs::write(&outside, b"x").unwrap();
    let outside = std::fs::canonicalize(&outside).unwrap();
    let args = serde_json::json!({"paths": [outside.to_str().unwrap()], "workspace": null});
    let err = check_invoke_permission(&access, &scope, "fs_download_grant", &args).unwrap_err();
    assert_eq!(err.code, "forbidden");
}

#[test]
fn invoke_permission_fs_paths_missing_empty_rejected() {
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let access = RootedAccess(vec![root], vec![]);
    let scope = crate::modules::web_remote::access::AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "s".into(),
        document_id: "d".into(),
        grant_epoch: 1,
        space_ids: Default::default(),
    };
    let args = serde_json::json!({});
    let err = check_invoke_permission(&access, &scope, "fs_download_grant", &args).unwrap_err();
    assert_eq!(err.code, "invalid_request");
    let args = serde_json::json!({"paths": []});
    let err = check_invoke_permission(&access, &scope, "fs_download_grant", &args).unwrap_err();
    assert_eq!(err.code, "invalid_request");
}

#[test]
fn invoke_permission_lsp_missing_root_rejected() {
    use tempfile::tempdir;
    let dir = tempdir().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let access = RootedAccess(vec![root], vec![]);
    let scope = crate::modules::web_remote::access::AccessScope {
        device_id: "dev".into(),
        tab: String::new(),
        session_id: "s".into(),
        document_id: "d".into(),
        grant_epoch: 1,
        space_ids: Default::default(),
    };
    let args = serde_json::json!({});
    let err = check_invoke_permission(&access, &scope, "lsp_spawn", &args).unwrap_err();
    assert_eq!(err.code, "invalid_request");
}
