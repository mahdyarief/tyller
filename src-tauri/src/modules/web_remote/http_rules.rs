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
body{{margin:0;padding:15vh 24px 24px;font:15px/1.6 'JetBrains Mono',ui-monospace,monospace;\
background:light-dark(#fff,{APP_BACKGROUND});color:light-dark(#222,#ddd)}}\
main{{max-width:480px;margin:0 auto}}\
h1{{margin:0 0 12px;font-size:20px;line-height:1.3;font-weight:600}}\
p,ul{{margin:0 0 12px}}ul{{padding-left:20px}}li{{margin-bottom:8px}}\
a{{display:inline-flex;align-items:center;min-height:44px;color:light-dark(#147442,#8bdba1)}}\
:focus-visible{{outline:2px solid;outline-offset:2px}}\
code{{font:inherit;font-size:13px;overflow-wrap:anywhere}}\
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

pub fn is_compressible(content_type: &str) -> bool {
    content_type.starts_with("text/")
        || content_type.starts_with("application/json")
        || matches!(
            content_type,
            "application/wasm" | "image/svg+xml" | "font/ttf"
        )
}

/// `gzip` in `Accept-Encoding`, unless it is refused with `q=0`.
pub fn accepts_gzip(headers: &hyper::HeaderMap) -> bool {
    headers
        .get_all(hyper::header::ACCEPT_ENCODING)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|item| {
            let (name, parameters) = item.split_once(';').unwrap_or((item, ""));
            let quality = parameters.trim().strip_prefix("q=").unwrap_or("1");
            name.trim().eq_ignore_ascii_case("gzip")
                && quality.trim().parse::<f32>().is_ok_and(|q| q > 0.0)
        })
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
mod tests;
