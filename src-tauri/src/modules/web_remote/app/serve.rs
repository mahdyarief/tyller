//! Serves `/app/` (the desktop `index.html` with `/app/remote-runtime.js`
//! injected first in `<head>`) and `/app/*` bundle files for devices with
//! the `app` grant.

use hyper::header::HeaderMap;
use hyper::{Response, StatusCode};

use super::super::http_rules::{self, WEB_INDEX};
use super::super::server::{
    asset_response, caller, secure, static_response, text, Body, CacheScope, Deps,
};

// A module: the runtime shares chunks with the monitor page. Module scripts
// run in document order, so it still runs before the app's own.
const RUNTIME_SCRIPT_TAG: &str = "<script type=\"module\" src=\"/app/remote-runtime.js\"></script>";

/// The runtime script first, then the install links: the desktop's
/// `index.html` must not carry a manifest, so `/app/` gets them here.
pub(crate) fn inject_runtime(html: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(html);
    let tags = [RUNTIME_SCRIPT_TAG, http_rules::INSTALL_LINKS].concat();
    let insert_at = text
        .to_ascii_lowercase()
        .find("<head>")
        .map_or(0, |pos| pos + "<head>".len());
    let mut out = String::with_capacity(text.len() + tags.len());
    out.push_str(&text[..insert_at]);
    out.push_str(&tags);
    out.push_str(&text[insert_at..]);
    out.into_bytes()
}

fn safe_app_key(rest: &str) -> Option<String> {
    if rest.is_empty() || rest.contains("..") || rest.contains('\\') || rest.starts_with('/') {
        return None;
    }
    Some(rest.to_string())
}

pub(crate) fn handle_app(
    deps: &Deps,
    headers: &HeaderMap,
    path: &str,
    head: bool,
) -> Response<Body> {
    let has_app = caller(deps, headers).is_some_and(|c| c.grant.app);
    if !has_app {
        if path == "/app" || path == "/app/" || path == "/app/index.html" {
            return match deps.assets.read(WEB_INDEX) {
                Some(bytes) => secure(asset_response(
                    StatusCode::OK,
                    "text/html; charset=utf-8",
                    "no-store",
                    bytes,
                    head,
                )),
                None => secure(text(StatusCode::FORBIDDEN, "App access is not granted.")),
            };
        }
        return secure(text(StatusCode::FORBIDDEN, "App access is not granted."));
    }

    if path == "/app" || path == "/app/" || path == "/app/index.html" {
        let Some(html) = deps.assets.read("index.html") else {
            return secure(text(StatusCode::NOT_FOUND, "Not found."));
        };
        let injected = inject_runtime(&html);
        return secure(asset_response(
            StatusCode::OK,
            "text/html; charset=utf-8",
            "no-store",
            injected,
            head,
        ));
    }

    let Some(rest) = path.strip_prefix("/app/") else {
        return secure(text(StatusCode::NOT_FOUND, "Not found."));
    };
    let Some(key) = safe_app_key(rest) else {
        return secure(text(StatusCode::NOT_FOUND, "Not found."));
    };
    let Some(bytes) = deps.assets.read(&key) else {
        return secure(text(StatusCode::NOT_FOUND, "Not found."));
    };
    secure(static_response(
        headers,
        &key,
        CacheScope::Device,
        bytes,
        head,
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;
    use std::sync::Arc;

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::watch;

    use crate::modules::web_remote::devices::{DeviceStore, Grant, Pairing};
    use crate::modules::web_remote::http_rules::HostPolicy;
    use crate::modules::web_remote::server::{accept_loop, Assets, Deps, TabEvents};
    use crate::modules::web_remote::stream::{PtySessions, StreamLimits};
    use crate::modules::web_remote::tabs::TabRegistry;

    struct FakeAssets;
    impl Assets for FakeAssets {
        fn read(&self, key: &str) -> Option<Vec<u8>> {
            match key {
                "index.html" => Some(
                    b"<!doctype html><html><head><title>Tyller</title></head><body></body></html>"
                        .to_vec(),
                ),
                "web-index.html" => {
                    Some(b"<!doctype html><html><head><title>Pair</title></head></html>".to_vec())
                }
                "remote-runtime.js" => Some(b"window.__TYLLER_REMOTE__=true;".to_vec()),
                "icons/icon-192.png" => Some(b"\x89PNG".to_vec()),
                "assets/main-abc123.js" => Some(b"export const a = 1;\n".repeat(200)),
                _ => None,
            }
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

    async fn get(port: u16, path: &str, cookie: Option<&str>) -> (u16, String, String) {
        get_as(port, &format!("localhost:{port}"), path, cookie).await
    }

    async fn get_as(
        port: u16,
        host: &str,
        path: &str,
        cookie: Option<&str>,
    ) -> (u16, String, String) {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        let mut req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n");
        if let Some(c) = cookie {
            req.push_str(&format!("Cookie: tyller_remote={c}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).await.unwrap();
        let text = String::from_utf8_lossy(&raw).into_owned();
        let (head, body) = text.split_once("\r\n\r\n").unwrap();
        let status: u16 = head
            .lines()
            .next()
            .unwrap()
            .split_whitespace()
            .nth(1)
            .unwrap()
            .parse()
            .unwrap();
        (status, head.to_string(), body.to_string())
    }

    fn deps(port: u16, devices: Arc<DeviceStore>) -> Deps {
        Deps {
            assets: Arc::new(FakeAssets),
            tabs: Arc::new(TabRegistry::new()),
            hosts: HostPolicy::loopback(port),
            viewers: Arc::new(AtomicUsize::new(0)),
            devices,
            pairing: Arc::new(Pairing::default()),
            sessions: Arc::new(NoPtys),
            limits: Arc::new(StreamLimits::default()),
            events: Arc::new(NoEvents),
            https: false,
            relay: None,
            schemes: None,
            ports: None,
            audit: None,
            rate_limit: None,
            transfers: None,
            access: Arc::new(crate::modules::web_remote::access::DenyAllAccess),
            documents: Arc::new(crate::modules::web_remote::access::DocumentRegistry::default()),
            qa_pairing_code: None,
            qa_space_ids: Default::default(),
        }
    }

    #[tokio::test]
    async fn an_unpaired_browser_may_read_the_manifest_and_icons_but_only_from_this_host() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (_stop_tx, stop_rx) = watch::channel(false);
        let deps = deps(port, Arc::new(DeviceStore::memory()));
        tokio::spawn(accept_loop(listener, deps, stop_rx));

        let (status, head, body) = get(port, "/manifest.webmanifest", None).await;
        assert_eq!(status, 200, "{body}");
        let head = head.to_ascii_lowercase();
        assert!(
            head.contains("content-type: application/manifest+json"),
            "{head}"
        );
        assert!(head.contains("cache-control: no-cache"), "{head}");
        let manifest: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(manifest["start_url"], "/app/");
        assert!(manifest["name"].as_str().unwrap().starts_with("Tyller · "));

        let (status, _, _) = get(port, "/icons/icon-192.png", None).await;
        assert_eq!(status, 200);

        let foreign = "evil.example";
        let (status, _, _) = get_as(port, foreign, "/manifest.webmanifest", None).await;
        assert_eq!(status, 403);
        let (status, _, _) = get_as(port, foreign, "/icons/icon-192.png", None).await;
        assert_eq!(status, 403);
    }

    #[tokio::test]
    async fn the_app_page_links_the_manifest() {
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
        let (_stop_tx, stop_rx) = watch::channel(false);
        tokio::spawn(accept_loop(listener, deps(port, devices), stop_rx));
        let (_, _, body) = get(port, "/app/", Some(&token)).await;
        assert!(
            body.contains("<link rel=\"manifest\" href=\"/manifest.webmanifest\">"),
            "{body}"
        );
        assert!(body.contains("rel=\"apple-touch-icon\""), "{body}");
        assert!(body.contains("name=\"theme-color\""), "{body}");
    }

    #[tokio::test]
    async fn app_route_requires_app_grant_and_injects_runtime_script() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(DeviceStore::memory());
        let (info, token) = devices.add("browser");
        let (_stop_tx, stop_rx) = watch::channel(false);
        tokio::spawn(accept_loop(listener, deps(port, devices.clone()), stop_rx));

        // Unpaired / no app grant gets pairing page on /app/ and 403 on /app/remote-runtime.js.
        let (status, _, body) = get(port, "/app/", None).await;
        assert_eq!(status, 200);
        assert!(body.contains("<title>Pair</title>"), "{body}");
        let (status, _, _) = get(port, "/app/remote-runtime.js", Some(&token)).await;
        assert_eq!(status, 403);

        // Grant app -> gets index.html with injected script and CSP without tauri:// or ipc://.
        assert!(devices.update(
            &info.id,
            Grant {
                input: false,
                tabs: false,
                app: true,
            }
        ));
        let (status, head, body) = get(port, "/app/", Some(&token)).await;
        assert_eq!(status, 200);
        assert!(
            body.contains("<head><script type=\"module\" src=\"/app/remote-runtime.js\"></script>"),
            "{body}"
        );
        let lower_head = head.to_ascii_lowercase();
        assert!(lower_head.contains("connect-src 'self'"), "{head}");
        assert!(lower_head.contains("worker-src 'self' blob:"), "{head}");
        assert!(lower_head.contains("wasm-unsafe-eval"), "{head}");
        assert!(!lower_head.contains("tauri://"), "{head}");
        assert!(!lower_head.contains("ipc://"), "{head}");

        let (status, _, body) = get(port, "/app/remote-runtime.js", Some(&token)).await;
        assert_eq!(status, 200);
        assert!(body.contains("__TYLLER_REMOTE__"), "{body}");
    }

    /// Only the build's hashed files are kept, and only by the paired device.
    #[tokio::test]
    async fn hashed_app_files_are_kept_and_compressed_and_pages_are_not() {
        use super::super::super::server::{static_response, CacheScope};
        use hyper::header::{HeaderMap, HeaderValue, ACCEPT_ENCODING};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let devices = Arc::new(DeviceStore::memory());
        let (info, token) = devices.add("browser");
        devices.update(
            &info.id,
            Grant {
                input: false,
                tabs: false,
                app: true,
            },
        );
        let (_stop_tx, stop_rx) = watch::channel(false);
        tokio::spawn(accept_loop(listener, deps(port, devices), stop_rx));

        let (status, head, body) = get(port, "/app/assets/main-abc123.js", Some(&token)).await;
        let head = head.to_ascii_lowercase();
        assert_eq!(status, 200);
        assert!(
            head.contains("cache-control: private, max-age=31536000, immutable"),
            "{head}"
        );
        assert!(head.contains("vary: accept-encoding"), "{head}");
        // A client that does not ask for gzip gets the plain file.
        assert!(!head.contains("content-encoding"), "{head}");
        assert!(body.starts_with("export const"), "{body}");
        let (status, _, _) = get(port, "/app/assets/main-abc123.js", None).await;
        assert_eq!(status, 403);
        for path in ["/app/", "/app/remote-runtime.js"] {
            let (_, head, _) = get(port, path, Some(&token)).await;
            assert!(
                head.to_ascii_lowercase()
                    .contains("cache-control: no-store"),
                "{path}: {head}"
            );
        }

        let source = b"export const a = 1;\n".repeat(200);
        let reply = |accept: &'static str, key: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(ACCEPT_ENCODING, HeaderValue::from_static(accept));
            static_response(&headers, key, CacheScope::Device, source.clone(), false)
        };
        let packed = reply("br, gzip;q=0.8", "assets/main-abc123.js");
        assert_eq!(packed.headers()["content-encoding"], "gzip");
        let bytes = http_body_util::BodyExt::collect(packed.into_body())
            .await
            .unwrap()
            .to_bytes();
        assert!(bytes.len() * 4 < source.len());
        let mut plain = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(&bytes[..]), &mut plain)
            .unwrap();
        assert_eq!(plain, source);
        for (accept, key) in [
            ("gzip;q=0", "assets/main-abc123.js"),
            ("gzip", "assets/photo-abc123.png"),
        ] {
            assert!(!reply(accept, key)
                .headers()
                .contains_key("content-encoding"));
        }
    }
}
