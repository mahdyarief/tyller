//! The request rules of the remote server, kept apart from the socket so
//! they can be tested: which Host may ask, which URL maps to a bundled file,
//! and what every response carries.

use std::net::IpAddr;
use std::sync::{Arc, OnceLock};

use hyper::header::{HeaderMap, ACCEPT, ORIGIN};
use hyper::StatusCode;

/// The monitor (the light view of the desktop's terminals): its file in the
/// bundle, and the one URL it is served at. The full app is at `/app/`.
pub const WEB_INDEX: &str = "web-index.html";
pub const MONITOR_PATH: &str = "/monitor";
/// Hashed build output; everything else is not served.
pub const ASSETS_PREFIX: &str = "/assets/";
/// Files from Vite's `public/` that the app loads by an absolute path (the
/// block watermark's logo, the notification sound, the boot screen's theme
/// pick, which can't be inline under the CSP). Listed one by one so the
/// relay page, the settings page and the desktop index stay unreachable.
/// The icons are the installed app's (see [`manifest_json`]).
const PUBLIC_FILES: [&str; 7] = [
    "logo.png",
    "notification.mp3",
    "theme-boot.js",
    "icons/icon-192.png",
    "icons/icon-512.png",
    "icons/icon-512-maskable.png",
    "icons/apple-touch-icon.png",
];
/// Third-party notices, also from `public/`: one level, plain names only.
const LICENSES_PREFIX: &str = "/licenses/";

/// The web app manifest: with its icons, the only thing served before
/// pairing besides the pages, so a browser can install `/app/` for this host.
pub const MANIFEST_PATH: &str = "/manifest.webmanifest";
/// The boot screen's dark background (`web-index.html`, `theme-boot.js`).
const APP_BACKGROUND: &str = "#141414";
/// What `/app/` and the monitor carry in `<head>` so a browser can install
/// them. Added where the remote serves the pages, never to the desktop's.
pub const INSTALL_LINKS: &str = "<link rel=\"manifest\" href=\"/manifest.webmanifest\">\
<meta name=\"theme-color\" content=\"#141414\">\
<link rel=\"apple-touch-icon\" href=\"/icons/apple-touch-icon.png\">\
<link rel=\"icon\" type=\"image/png\" href=\"/logo.png\">";

/// The name an installed app carries: the machine the browser asked for (the
/// first label of a MagicDNS or host name), or this system's name when it
/// asked by address. One install per host, told apart by this name.
pub fn machine_name(host: Option<&str>, system: Option<String>) -> String {
    let asked = host
        .map(|host| host.trim().to_ascii_lowercase())
        .and_then(|host| split_host_port(&host).map(|(name, _)| name.to_string()));
    let by_name = asked.filter(|name| {
        name != "localhost"
            && name
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
                .is_err()
    });
    by_name
        .or(system)
        .and_then(|name| name.split('.').next().map(str::to_string))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "Tyller".to_string())
}

pub fn manifest_json(machine: &str) -> serde_json::Value {
    serde_json::json!({
        "name": format!("Tyller · {machine}"),
        "short_name": machine,
        "id": "/app/",
        "start_url": "/app/",
        "scope": "/",
        "display": "standalone",
        "background_color": APP_BACKGROUND,
        "theme_color": APP_BACKGROUND,
        "icons": [
            { "src": "/icons/icon-192.png", "sizes": "192x192", "type": "image/png" },
            { "src": "/icons/icon-512.png", "sizes": "512x512", "type": "image/png" },
            {
                "src": "/icons/icon-512-maskable.png",
                "sizes": "512x512",
                "type": "image/png",
                "purpose": "maskable"
            }
        ],
        "shortcuts": [
            { "name": "App", "url": "/app/" },
            { "name": "Monitor", "url": MONITOR_PATH }
        ]
    })
}

/// No inline script anywhere: the page and every bundle come from Tyller's
/// own bundle, and the Ghostty core is WASM. `wasm-unsafe-eval` is what
/// instantiating an inline module needs in current browsers.
pub const CSP: &str = "default-src 'self'; \
script-src 'self' 'wasm-unsafe-eval'; \
style-src 'self' 'unsafe-inline'; \
img-src 'self' data: blob:; \
font-src 'self' data:; \
connect-src 'self'; \
worker-src 'self' blob:; \
media-src 'self' blob:; \
frame-ancestors 'none'; \
base-uri 'none'; \
form-action 'self'";

/// This machine's own MagicDNS name. Shared with the running listener, because
/// Tailscale may answer after it started; set once, so a changed name counts
/// from the next start.
#[derive(Clone, Debug, Default)]
pub struct OwnName(Arc<OnceLock<String>>);

impl OwnName {
    pub fn set(&self, dns: &str) {
        let _ = self.0.set(dns.trim_end_matches('.').to_ascii_lowercase());
    }

    /// The full name (a trailing dot is the same name) or its first label.
    fn is(&self, host: &str) -> bool {
        self.0.get().is_some_and(|own| {
            !own.is_empty()
                && (host.strip_suffix('.').unwrap_or(host) == own
                    || own.split('.').next() == Some(host))
        })
    }
}

/// Which `Host` headers name this server. Only the names the user chose (this
/// machine, the bound address, a MagicDNS name) and IP literals pass: a
/// public DNS name that resolves here is how a website in the user's browser
/// would reach the server (DNS rebinding).
#[derive(Clone, Debug)]
pub struct HostPolicy {
    pub port: u16,
    /// Host names allowed beside IP literals, lowercase, without a port.
    pub names: Vec<String>,
    /// Any IP literal is fine (the server listens on every interface).
    pub any_ip: bool,
    /// Behind `tailscale serve`, the browser asks for `https://<name>/` with
    /// no port at all.
    pub allow_default_port: bool,
    /// Allowed on the listener's own port only.
    pub own: OwnName,
}

impl HostPolicy {
    #[cfg(test)]
    pub fn loopback(port: u16) -> Self {
        Self {
            port,
            names: vec!["localhost".into(), "127.0.0.1".into(), "[::1]".into()],
            any_ip: false,
            allow_default_port: false,
            own: OwnName::default(),
        }
    }

    pub fn allows(&self, host: Option<&str>) -> bool {
        let Some(host) = host else { return false };
        let host = host.trim().to_ascii_lowercase();
        let Some((name, given_port)) = split_host_port(&host) else {
            return false;
        };
        // A browser leaves port 80 out.
        if given_port.unwrap_or(80) == self.port && self.own.is(name) {
            return true;
        }
        if let Some(given) = given_port {
            // Behind `tailscale serve` the browser sees https://<name>/ with
            // an explicit :443, and a proxied Host may keep it. Accept 443
            // when the default-port rule is on; the listener port is the
            // fallback for direct hits.
            if given != self.port && !(self.allow_default_port && given == 443) {
                return false;
            }
        } else if !self.allow_default_port {
            return false;
        }
        if self.names.iter().any(|allowed| allowed == name) {
            return true;
        }
        match name
            .trim_start_matches('[')
            .trim_end_matches(']')
            .parse::<IpAddr>()
        {
            Ok(ip) => ip.is_loopback() || self.any_ip,
            Err(_) => false,
        }
    }
}

fn split_host_port(host: &str) -> Option<(&str, Option<u16>)> {
    let children = host.split_once(':');
    if host.starts_with('[') {
        let end = host.find(']')?;
        let rest = &host[end + 1..];
        let name = &host[..=end];
        if rest.is_empty() {
            return Some((name, None));
        }
        return Some((name, Some(rest.strip_prefix(':')?.parse().ok()?)));
    }
    match children {
        Some((name, port)) if !name.is_empty() && !port.contains(':') => {
            Some((name, Some(port.parse().ok()?)))
        }
        Some(_) => None,
        None => Some((host, None)),
    }
    .filter(|(name, _)| !name.is_empty())
}

/// A person opened this URL: only a browser's page load asks for HTML. The
/// API, the assets and a WebSocket get plain text.
pub fn wants_page(headers: &HeaderMap) -> bool {
    headers
        .get_all(ACCEPT)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .any(|value| value.to_ascii_lowercase().contains("text/html"))
}

const SHOWN_HOST_CHARS: usize = 60;

fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// `next` is trusted HTML; everything else is escaped. An installed app has no
/// address bar and no reload button, so the page links to itself.
fn page(path: &str, title: &str, what: &str, asked: Option<&str>, next: &str) -> String {
    let title = escape(title);
    // One leading slash: `//host` and `/\host` would lead to another site.
    let again = escape(path.trim_start_matches(['/', '\\']));
    let asked = asked.map_or(String::new(), |host| {
        let cut = if host.chars().count() > SHOWN_HOST_CHARS {
            "…"
        } else {
            ""
        };
        let shown: String = host.chars().take(SHOWN_HOST_CHARS).collect();
        format!("<p>Asked for: <code>{}{cut}</code></p>", escape(&shown))
    });
    format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
<title>{title}</title><style>\
:root{{color-scheme:light dark}}\
body{{margin:0;padding:15vh 24px 24px;font:15px/1.6 system-ui,sans-serif;\
background:light-dark(#fff,{APP_BACKGROUND});color:light-dark(#222,#ddd)}}\
main{{max-width:480px;margin:0 auto}}\
h1{{margin:0 0 12px;font-size:20px;line-height:1.3;font-weight:600}}\
p,ul{{margin:0 0 12px}}ul{{padding-left:20px}}li{{margin-bottom:8px}}\
a{{color:inherit}}code{{font-family:ui-monospace,monospace;font-size:13px;overflow-wrap:anywhere}}\
</style></head><body><main><h1>{title}</h1><p>{}</p>{asked}{next}\
<p><a href=\"/{again}\">Try again</a></p></main></body></html>",
        escape(what)
    )
}

/// The page for a refused `Host`. A rebinding site can read it, so it names
/// nothing of this machine: no real name, address or version.
pub fn refused_host_page(host: Option<&str>, path: &str) -> String {
    page(
        path,
        "Tyller does not answer to this address",
        "This page or installed app uses an address that Tyller does not know. Tyller refuses those, so that other websites cannot reach it.",
        host,
        "<p>If trying again does not help:</p><ul>\
<li>On the computer, open Settings, Remote. Open the address shown there in a browser.</li>\
<li>If this is an installed app, remove it and install it again from that address.</li>\
<li>Behind your own proxy or tunnel, start Tyller with <code>--public-host &lt;name&gt;</code>.</li></ul>",
    )
}

/// The page for an error on a URL a person can open: an unknown address, a
/// file of the full app, a forwarded port, a download link. `None` for the
/// rest, which only Tyller's own pages ask for.
pub fn dead_end_page(path: &str, status: StatusCode, message: &str) -> Option<String> {
    let download = path.starts_with("/api/app/download/");
    let port = path == "/proxy" || path.starts_with("/proxy/");
    if !download && (path.starts_with("/api/") || path.starts_with("/scheme/")) {
        return None;
    }
    let (title, next) = match status {
        StatusCode::UNAUTHORIZED => (
            "This browser is not paired",
            "<p><a href=\"/monitor\">Pair this browser</a>, then try again.</p>",
        ),
        StatusCode::FORBIDDEN if port => (
            "This port is not open here",
            "<p>Start the server in a terminal of Tyller, and check that this device has App in Settings, Remote on the computer.</p>",
        ),
        StatusCode::FORBIDDEN => (
            "This device may not open this",
            "<p>Give it App in Settings, Remote on the computer, or <a href=\"/monitor\">open the monitor</a>.</p>",
        ),
        StatusCode::NOT_FOUND if download => (
            "This download is no longer here",
            "<p>A download link works once, for a short time. Start the download again in Tyller.</p>",
        ),
        StatusCode::NOT_FOUND => (
            "Nothing is at this address",
            "<p>Open <a href=\"/app/\">the full app</a> or <a href=\"/monitor\">the monitor</a>.</p>",
        ),
        StatusCode::BAD_GATEWAY => (
            "The local server does not answer",
            "<p>Check that it runs on the computer.</p>",
        ),
        _ => ("Tyller could not open this", "<p>Wait a moment.</p>"),
    };
    Some(page(path, title, message, None, next))
}

/// The cookie a paired device carries. `HttpOnly` and `SameSite=Strict`, so
/// page script cannot read it and no other site can send it.
pub const DEVICE_COOKIE: &str = "tyller_remote";
/// The name before the product became Tyller: devices paired then still carry it, for up to a year.
pub const OLD_DEVICE_COOKIE: &str = "terax_remote";

pub fn is_device_cookie(name: &str) -> bool {
    name == DEVICE_COOKIE || name == OLD_DEVICE_COOKIE
}
/// Solid monitor document correlation header (B/C binding).
pub const DOCUMENT_HEADER: &str = "x-tyller-document";
pub const VERSION_HEADER: &str = "x-tyller-version";
/// Every POST must carry this, so a plain HTML form cannot reach the API.
pub const REMOTE_HEADER: &str = "x-tyller-remote";

pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    let header = headers.get(hyper::header::COOKIE)?.to_str().ok()?;
    header.split(';').find_map(|pair| {
        let (key, value) = pair.trim().split_once('=')?;
        (key == name).then(|| value.trim().to_string())
    })
}

/// A browser telling us another site made this request.
pub fn is_cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.eq_ignore_ascii_case("cross-site"))
}

/// The `Origin` names the same server the `Host` does. The scheme is not
/// compared: behind `tailscale serve` the browser speaks HTTPS while the
/// listener behind it speaks HTTP. A cross-site page cannot forge either.
pub fn same_origin(headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN).and_then(|value| value.to_str().ok()) else {
        return false;
    };
    let Some(host) = headers
        .get(hyper::header::HOST)
        .and_then(|value| value.to_str().ok())
    else {
        return false;
    };
    let origin = origin.trim().to_ascii_lowercase();
    let rest = origin
        .strip_prefix("https://")
        .or_else(|| origin.strip_prefix("http://"));
    rest.is_some_and(|rest| rest == host.trim().to_ascii_lowercase())
}

pub fn remote_header_present(headers: &HeaderMap) -> bool {
    headers.contains_key(REMOTE_HEADER)
}

/// The bundled file a URL names, or `None` for anything not part of the web
/// client. The result is an `asset_resolver` key, never a disk path, and it
/// can only be the page or a file under `assets/`.
pub fn asset_key(path: &str) -> Option<String> {
    if path == MONITOR_PATH || path == "/monitor/" {
        return Some(WEB_INDEX.to_string());
    }
    if let Some(name) = path
        .strip_prefix('/')
        .filter(|name| PUBLIC_FILES.contains(name))
    {
        return Some(name.to_string());
    }
    if let Some(name) = path.strip_prefix(LICENSES_PREFIX) {
        let decoded = percent_encoding::percent_decode_str(name)
            .decode_utf8()
            .ok()?;
        if decoded.is_empty()
            || decoded.starts_with('.')
            || decoded.contains(['/', '\\', '\0', ':'])
        {
            return None;
        }
        return Some(format!("licenses/{decoded}"));
    }
    let rest = path.strip_prefix(ASSETS_PREFIX)?;
    if rest.is_empty() {
        return None;
    }
    let mut key = String::with_capacity(ASSETS_PREFIX.len() + rest.len());
    key.push_str("assets/");
    for segment in rest.split('/') {
        let decoded = percent_encoding::percent_decode_str(segment)
            .decode_utf8()
            .ok()?;
        if decoded.is_empty()
            || decoded.starts_with('.')
            || decoded.contains(['/', '\\', '\0', ':'])
        {
            return None;
        }
        key.push_str(&decoded);
        key.push('/');
    }
    key.pop();
    Some(key)
}

/// Hashed build output never changes; the HTML must never be stale.
pub fn is_immutable(path: &str) -> bool {
    path.starts_with(ASSETS_PREFIX)
}

/// The `Cache-Control` for a static file.
pub fn cache_control(path: &str) -> &'static str {
    if is_immutable(path) {
        "public, max-age=31536000, immutable"
    } else if path == "/logo.png" || path.starts_with("/icons/") {
        // The tab icon: a browser asks for it last, and with `no-store` it asks
        // on every load, behind the page's own held connections.
        "public, max-age=86400"
    } else {
        "no-store"
    }
}

pub fn content_type(key: &str) -> &'static str {
    match key.rsplit('.').next().unwrap_or_default() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "wasm" => "application/wasm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_chosen_names_and_ip_literals_may_ask() {
        let loopback = HostPolicy::loopback(7600);
        assert!(loopback.allows(Some("localhost:7600")));
        assert!(loopback.allows(Some("127.0.0.1:7600")));
        assert!(loopback.allows(Some("[::1]:7600")));
        assert!(!loopback.allows(Some("localhost:7601")));
        assert!(!loopback.allows(Some("localhost")));
        assert!(!loopback.allows(Some("evil.example:7600")));
        assert!(!loopback.allows(None));

        let tailnet = HostPolicy {
            names: vec![
                "localhost".into(),
                "100.64.12.34".into(),
                "box.tail.ts.net".into(),
            ],
            ..loopback.clone()
        };
        assert!(tailnet.allows(Some("100.64.12.34:7600")));
        assert!(tailnet.allows(Some("box.tail.ts.net:7600")));
        assert!(!tailnet.allows(Some("100.64.12.35:7600")));
        assert!(tailnet.allows(Some("127.0.0.1:7600")));

        let lan = HostPolicy {
            any_ip: true,
            ..loopback.clone()
        };
        assert!(lan.allows(Some("192.168.1.4:7600")));
        assert!(!lan.allows(Some("evil.example:7600")));

        let tls = HostPolicy {
            allow_default_port: true,
            ..tailnet.clone()
        };
        assert!(tls.allows(Some("box.tail.ts.net")));
        assert!(tls.allows(Some("box.tail.ts.net:443")));
        assert!(tls.allows(Some("box.tail.ts.net:7600")));
        assert!(!tls.allows(Some("evil.example:443")));
        assert!(!tls.allows(Some("evil.example")));
        assert!(!tls.allows(Some("box.tail.ts.net:8443")));
    }

    #[test]
    fn the_machines_own_name_is_allowed_on_the_listeners_port_once_known() {
        let policy = HostPolicy::loopback(7600);
        let listener = policy.clone();
        assert!(!listener.allows(Some("box.tail1.ts.net:7600")));
        assert!(!listener.allows(Some(":7600")));
        policy.own.set("Box.tail1.ts.net.");
        for host in [
            "box.tail1.ts.net:7600",
            "BOX.Tail1.ts.net:7600",
            "box.tail1.ts.net.:7600",
            "box:7600",
            "Box:7600",
        ] {
            assert!(listener.allows(Some(host)), "{host}");
        }
        for host in [
            "box.tail1.ts.net",
            "box.tail1.ts.net:443",
            "box.tail1.ts.net:7601",
            "box",
            "box:80",
            "other.tail1.ts.net:7600",
            "tail1.ts.net:7600",
            "a.box.tail1.ts.net:7600",
            "evilbox.tail1.ts.net:7600",
            "box.tail1.ts.net.evil.example:7600",
            "box.evil.example:7600",
            "box.tail1.ts.net..:7600",
            "box.tail1:7600",
            ".:7600",
        ] {
            assert!(!listener.allows(Some(host)), "{host}");
        }
        // Later answers do not change a running listener.
        policy.own.set("new.tail1.ts.net");
        assert!(!listener.allows(Some("new.tail1.ts.net:7600")));

        let nameless = HostPolicy::loopback(7600);
        nameless.own.set(".");
        assert!(!nameless.allows(Some(".:7600")));

        let web = HostPolicy::loopback(80);
        web.own.set("box.tail1.ts.net");
        assert!(web.allows(Some("box")));
        assert!(web.allows(Some("box.tail1.ts.net:80")));
    }

    #[test]
    fn the_refused_host_is_shown_escaped_and_short() {
        let html = refused_host_page(Some("<script>alert('1')</script>&\"x\""), "/app/");
        assert!(html.contains("&lt;script&gt;alert(&#39;1&#39;)&lt;/script&gt;&amp;&quot;x&quot;"));
        assert!(!html.contains("<script"));
        assert!(html.contains("--public-host &lt;name&gt;"));

        let long = refused_host_page(Some(&"a".repeat(300)), "/");
        assert!(long.contains(&format!("<code>{}…</code>", "a".repeat(60))));
        assert!(!long.contains(&"a".repeat(61)));
        assert!(!refused_host_page(None, "/").contains("Asked for"));
    }

    #[test]
    fn try_again_stays_on_this_host() {
        for (path, link) in [
            ("/app/", "/app/"),
            ("/", "/"),
            ("//evil.example/x", "/evil.example/x"),
            ("/\\/evil.example", "/evil.example"),
            ("https://evil.example", "/https://evil.example"),
            ("/a\"><b>", "/a&quot;&gt;&lt;b&gt;"),
        ] {
            let html = refused_host_page(None, path);
            let expected = format!("<a href=\"{link}\">Try again</a>");
            assert!(html.contains(&expected), "{path}: {html}");
        }
    }

    #[test]
    fn only_urls_a_person_opens_get_a_page() {
        let page = |path, status| dead_end_page(path, status, "Why <b>");
        assert!(page("/nope", StatusCode::NOT_FOUND)
            .unwrap()
            .contains("Why &lt;b&gt;"));
        assert!(page("/proxy/3000/", StatusCode::BAD_GATEWAY)
            .unwrap()
            .contains("local server"));
        assert!(page("/api/app/download/x", StatusCode::NOT_FOUND)
            .unwrap()
            .contains("download again"));
        assert!(page("/api/me", StatusCode::UNAUTHORIZED).is_none());
        assert!(page("/scheme/tyller-pty/x", StatusCode::NOT_FOUND).is_none());

        let mut headers = HeaderMap::new();
        assert!(!wants_page(&headers));
        headers.insert(ACCEPT, "*/*".parse().unwrap());
        assert!(!wants_page(&headers));
        headers.insert(ACCEPT, "text/html,application/xhtml+xml".parse().unwrap());
        assert!(wants_page(&headers));
    }

    #[test]
    fn an_installed_app_is_named_for_the_machine_the_browser_asked() {
        let system = || Some("Desk-Box.local".to_string());
        assert_eq!(machine_name(Some("box.tail1234.ts.net"), system()), "box");
        assert_eq!(
            machine_name(Some("Box.tail1234.ts.net:18761"), system()),
            "box"
        );
        assert_eq!(machine_name(Some("desk-box:18761"), system()), "desk-box");
        for by_address in [
            "127.0.0.1:18761",
            "[::1]:18761",
            "localhost:18761",
            "100.64.12.34",
        ] {
            assert_eq!(
                machine_name(Some(by_address), system()),
                "Desk-Box",
                "{by_address}"
            );
        }
        assert_eq!(machine_name(None, None), "Tyller");
    }

    #[test]
    fn the_manifest_installs_the_app_for_one_host() {
        let manifest = manifest_json("box");
        assert_eq!(manifest["name"], "Tyller · box");
        assert_eq!(manifest["short_name"], "box");
        assert_eq!(manifest["id"], "/app/");
        assert_eq!(manifest["start_url"], "/app/");
        assert_eq!(manifest["scope"], "/");
        assert_eq!(manifest["display"], "standalone");
        assert_eq!(manifest["background_color"], "#141414");
        assert_eq!(manifest["theme_color"], "#141414");
        let icons = manifest["icons"].as_array().unwrap();
        for icon in icons {
            let src = icon["src"].as_str().unwrap();
            assert!(asset_key(src).is_some(), "{src} is not served");
        }
        assert!(icons.iter().any(|i| i["sizes"] == "192x192"));
        assert!(icons
            .iter()
            .any(|i| i["sizes"] == "512x512" && i["purpose"] == "maskable"));
        let shortcuts: Vec<_> = manifest["shortcuts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["url"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(shortcuts, ["/app/", "/monitor"]);
    }

    #[test]
    fn the_listed_public_files_are_served_and_nothing_else_at_the_root() {
        assert_eq!(
            asset_key("/icons/icon-512-maskable.png"),
            Some("icons/icon-512-maskable.png".into())
        );
        assert_eq!(asset_key("/icons/other.png"), None);
        assert_eq!(
            cache_control("/icons/icon-192.png"),
            "public, max-age=86400"
        );
        assert_eq!(asset_key("/logo.png"), Some("logo.png".into()));
        assert_eq!(
            asset_key("/notification.mp3"),
            Some("notification.mp3".into())
        );
        assert_eq!(asset_key("/theme-boot.js"), Some("theme-boot.js".into()));
        assert_eq!(
            asset_key("/licenses/terminal-symbols.txt"),
            Some("licenses/terminal-symbols.txt".into())
        );
        for bad in [
            "/remote-relay.html",
            "/settings.html",
            "/index.html",
            "/remote-runtime.js",
            "/licenses/",
            "/licenses/../web-index.html",
            "/licenses/%2e%2e/web-index.html",
            "/licenses/a/b.txt",
            "/licenses/.hidden",
            "/.logo.png",
            "/logo.png/x",
        ] {
            assert_eq!(asset_key(bad), None, "{bad}");
        }
        assert_eq!(content_type("logo.png"), "image/png");
        assert_eq!(content_type("notification.mp3"), "audio/mpeg");
        assert_eq!(content_type("licenses/x.txt"), "text/plain; charset=utf-8");
        assert!(!is_immutable("/logo.png"));
        assert_eq!(cache_control("/logo.png"), "public, max-age=86400");
        assert_eq!(cache_control("/theme-boot.js"), "no-store");
        assert_eq!(cache_control("/monitor"), "no-store");
    }

    #[test]
    fn only_the_page_and_hashed_assets_map_to_files() {
        assert_eq!(asset_key("/monitor"), Some("web-index.html".into()));
        assert_eq!(asset_key("/monitor/"), Some("web-index.html".into()));
        // The page has one address; the bundle's file name is not one.
        assert_eq!(asset_key("/web-index.html"), None);
        assert_eq!(asset_key("/"), None);
        assert_eq!(
            asset_key("/assets/index-a1b2.js"),
            Some("assets/index-a1b2.js".into())
        );
        assert_eq!(
            asset_key("/assets/fonts/mono.woff2"),
            Some("assets/fonts/mono.woff2".into())
        );
        for bad in [
            "/index.html",
            "/settings.html",
            "/assets/",
            "/assets/../web-index.html",
            "/assets/%2e%2e/x",
            "/assets/a%2Fb.js",
            "/assets/C:/x.js",
            "/assets/.env",
            "/../dist/web-index.html",
            "/api/tabs",
        ] {
            assert_eq!(asset_key(bad), None, "{bad}");
        }
    }

    #[test]
    fn cookies_are_found_by_name_and_post_checks_are_strict() {
        let mut headers = HeaderMap::new();
        headers.insert(
            hyper::header::COOKIE,
            "other=1; tyller_remote=abc; third=2".parse().unwrap(),
        );
        assert_eq!(cookie(&headers, DEVICE_COOKIE).as_deref(), Some("abc"));
        assert_eq!(cookie(&headers, "missing"), None);

        headers.insert(hyper::header::HOST, "box.tail.ts.net:7600".parse().unwrap());
        headers.insert(ORIGIN, "https://box.tail.ts.net:7600".parse().unwrap());
        assert!(same_origin(&headers));
        headers.insert(ORIGIN, "http://box.tail.ts.net:7600".parse().unwrap());
        assert!(same_origin(&headers));
        headers.insert(ORIGIN, "https://evil.example".parse().unwrap());
        assert!(!same_origin(&headers));
        assert!(!same_origin(&HeaderMap::new()));

        headers.insert("sec-fetch-site", "cross-site".parse().unwrap());
        assert!(is_cross_site(&headers));
        headers.insert("sec-fetch-site", "same-origin".parse().unwrap());
        assert!(!is_cross_site(&headers));

        let mut post = HeaderMap::new();
        assert!(!remote_header_present(&post));
        post.insert(REMOTE_HEADER, "1".parse().unwrap());
        assert!(remote_header_present(&post));
    }

    #[test]
    fn html_is_never_cached_and_assets_are_immutable() {
        assert!(!is_immutable("/monitor"));
        assert!(is_immutable("/assets/x.js"));
        assert_eq!(
            content_type("assets/x.js"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type("core.wasm"), "application/wasm");
        assert!(CSP.contains("frame-ancestors 'none'"));
        assert!(!CSP.contains("'unsafe-eval'"), "only wasm-unsafe-eval");
    }
}
