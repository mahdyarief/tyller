//! Shared `--remote-serve` parser and the validated hand-off to the Solid
//! app. React parsed this in `web_remote/mod.rs` and started the listener
//! in the app; Solid splits the work: this crate only parses (strictly)
//! and launches the trusted app binary (resolved by the integrator in
//! [`super::solid_app::solid_app_path`]) with the validated flags. No
//! shell evaluation, no PATH fallback, no control request, no recursive
//! self-launch: the app path is an explicit argument or comes from that
//! one trusted resolver, and it must never be this CLI binary.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::{Command, ExitStatus};

/// The port used when `--port` is absent (brief deliverable 4 default).
pub const DEFAULT_PORT: u16 = 7681;

/// Where the remote listener binds (React `a47cc56c`): loopback or this
/// machine's Tailscale address. `all`/`lan` stay rejected on this launch
/// path, and a bare IP literal maps by range (loopback IP -> Loopback,
/// `100.64.0.0/10` -> Tailscale, anything else rejected).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServeBind {
    Loopback,
    Tailscale,
}

impl ServeBind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Loopback => "loopback",
            Self::Tailscale => "tailscale",
        }
    }
}

/// `--remote-serve` asks for: loopback HTTP unless `--https` is given.
/// A Tailscale bind with neither `--https` nor `--no-https` defaults to
/// HTTPS, matching the systemd unit (`--remote-serve --bind tailscale
/// --port 7681`): the `tailscale serve` 443 proxy is then claimed or
/// adopted read-only and the MagicDNS host gets Secure cookies.
/// HTTPS only applies to a Tailscale bind (via `tailscale serve` in the
/// app, React parity); this parser never downgrades an `--https`
/// request to HTTP silently. `--public-host <name>` names the verified
/// MagicDNS host to allow in the Host allowlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServeOptions {
    pub bind: ServeBind,
    pub port: u16,
    pub https: bool,
    pub public_host: Option<String>,
}

impl Default for ServeOptions {
    fn default() -> Self {
        Self {
            bind: ServeBind::Loopback,
            port: DEFAULT_PORT,
            https: false,
            public_host: None,
        }
    }
}

/// Parse serve arguments (excluding argv[0]). Returns `Ok(None)` when the
/// `--remote-serve` marker is absent, leaving normal CLI handling
/// unchanged. When present, accepts `--remote-serve`, `--bind loopback`,
/// `--bind this-computer`, `--bind tailscale` or a bare loopback /
/// Tailscale-range IP literal, `--port N`, `--https` or `--no-https`, with
/// `--flag=value` spellings for the value flags. Rejects zero ports,
/// duplicates, unknown serve flags, `--bind all`/`lan`, and any other IP.
pub fn parse_serve_args<I, S>(args: I) -> Result<Option<ServeOptions>, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<OsStr>,
{
    let mut marked = false;
    let mut port: Option<u16> = None;
    let mut bind: Option<ServeBind> = None;
    let mut https_seen: Option<bool> = None;
    let mut public_host: Option<String> = None;
    let mut https_flag = false;
    let mut no_https_flag = false;

    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let arg = arg.as_ref();
        let text = arg
            .to_str()
            .ok_or_else(|| "serve argument is not valid UTF-8".to_string())?;
        match text {
            "--remote-serve" => {
                if marked {
                    return Err("duplicate --remote-serve".to_string());
                }
                marked = true;
            }
            "--https" => {
                if https_flag || no_https_flag {
                    return Err("duplicate --https/--no-https".to_string());
                }
                https_flag = true;
                https_seen = Some(true);
            }
            "--no-https" => {
                if https_flag || no_https_flag {
                    return Err("duplicate --https/--no-https".to_string());
                }
                no_https_flag = true;
                https_seen = Some(false);
            }
            "--bind" => {
                if bind.is_some() {
                    return Err("duplicate --bind".to_string());
                }
                let value = iter
                    .next()
                    .ok_or_else(|| "--bind requires a value".to_string())?;
                bind = Some(check_bind(value.as_ref())?);
            }
            "--port" => {
                if port.is_some() {
                    return Err("duplicate --port".to_string());
                }
                let value = iter
                    .next()
                    .ok_or_else(|| "--port requires a value".to_string())?;
                port = Some(parse_port(value.as_ref())?);
            }
            "--public-host" => {
                if public_host.is_some() {
                    return Err("duplicate --public-host".to_string());
                }
                let value = iter
                    .next()
                    .ok_or_else(|| "--public-host requires a value".to_string())?;
                let value = value
                    .as_ref()
                    .to_str()
                    .ok_or_else(|| "--public-host is not valid UTF-8".to_string())?;
                if value.is_empty()
                    || value.starts_with('-')
                    || value.contains(|c: char| c.is_whitespace() || c == '/' || c == ':')
                {
                    return Err(format!("invalid --public-host '{value}'"));
                }
                public_host = Some(value.to_string());
            }
            _ if text.starts_with("--bind=") => {
                if bind.is_some() {
                    return Err("duplicate --bind".to_string());
                }
                bind = Some(check_bind(OsStr::new(&text["--bind=".len()..]))?);
            }
            _ if text.starts_with("--public-host=") => {
                if public_host.is_some() {
                    return Err("duplicate --public-host".to_string());
                }
                let value = &text["--public-host=".len()..];
                if value.is_empty()
                    || value.starts_with('-')
                    || value.contains(|c: char| c.is_whitespace() || c == '/' || c == ':')
                {
                    return Err(format!("invalid --public-host '{value}'"));
                }
                public_host = Some(value.to_string());
            }
            _ if text.starts_with("--port=") => {
                if port.is_some() {
                    return Err("duplicate --port".to_string());
                }
                port = Some(parse_port(OsStr::new(&text["--port=".len()..]))?);
            }
            _ => {
                // Non-serve subcommands (remote inventory, ping, ...) reach
                // this parser before normal CLI routing; leave them alone
                // unless --remote-serve was already seen.
                if !marked {
                    return Ok(None);
                }
                return Err(format!("unknown serve flag '{text}'"));
            }
        }
    }

    if !marked {
        return Ok(None);
    }
    let bind = bind.unwrap_or(ServeBind::Loopback);
    Ok(Some(ServeOptions {
        https: https_seen.unwrap_or(bind == ServeBind::Tailscale),
        bind,
        port: port.unwrap_or(DEFAULT_PORT),
        public_host,
    }))
}

fn check_bind(value: &OsStr) -> Result<ServeBind, String> {
    let value = value
        .to_str()
        .ok_or_else(|| "--bind value is not valid UTF-8".to_string())?;
    match value {
        "loopback" | "this-computer" | "127.0.0.1" | "::1" | "[::1]" => {
            Ok(ServeBind::Loopback)
        }
        "tailscale" => Ok(ServeBind::Tailscale),
        _ => match value.parse::<std::net::Ipv4Addr>() {
            // Bare IP literal (React `--bind <ip>`): map by range only.
            Ok(ip) if ip.is_loopback() => Ok(ServeBind::Loopback),
            Ok(ip) if ip.octets()[0] == 100 && (64..=127u8).contains(&ip.octets()[1]) => {
                Ok(ServeBind::Tailscale)
            }
            _ => Err(format!(
                "unsupported --bind '{value}': use loopback, tailscale, or a loopback/Tailscale IP"
            )),
        },
    }
}

fn parse_port(value: &OsStr) -> Result<u16, String> {
    let value = value
        .to_str()
        .ok_or_else(|| "--port value is not valid UTF-8".to_string())?;
    let port: u16 = value
        .parse()
        .map_err(|_| format!("invalid --port '{value}'"))?;
    if port == 0 {
        return Err("--port must be a nonzero port".to_string());
    }
    Ok(port)
}

/// The validated argument vector handed to the app: the marker first,
/// then the value flags in canonical spaced form.
pub fn serve_argv(options: &ServeOptions) -> Vec<OsString> {
    let mut argv = vec![OsString::from("--remote-serve")];
    argv.push("--bind".into());
    argv.push(options.bind.as_str().into());
    argv.push("--port".into());
    argv.push(options.port.to_string().into());
    argv.push(if options.https {
        "--https".into()
    } else {
        "--no-https".into()
    });
    if let Some(host) = &options.public_host {
        argv.push("--public-host".into());
        argv.push(host.into());
    }
    argv
}

/// How one launch seam runs. Production uses [`real_launcher`]; tests
/// inject a fake so no real binary is ever started.
pub type Launcher<'a> = &'a dyn Fn(&Path, &[OsString]) -> io::Result<ExitStatus>;

/// The production launcher: direct exec of the given path with the
/// validated argv. No shell, no PATH search.
pub fn real_launcher(app: &Path, argv: &[OsString]) -> io::Result<ExitStatus> {
    Command::new(app).args(argv).status()
}

/// Resolve the trusted app via the integrator resolver and launch it.
pub fn run_serve(options: &ServeOptions, app: &Path) -> io::Result<ExitStatus> {
    run_serve_with(options, app, &real_launcher)
}

/// Launch `app` with the validated serve arguments through `launch`.
/// Refuses a relative path, a missing/non-file path, and self-launch
/// (an app path that is this CLI binary). Never falls back to PATH.
pub fn run_serve_with(
    options: &ServeOptions,
    app: &Path,
    launch: Launcher<'_>,
) -> io::Result<ExitStatus> {
    validate_app_path(app)?;
    launch(app, &serve_argv(options))
}

/// The integrator-supplied trusted resolution, then launch.
pub fn run_serve_resolved(options: &ServeOptions) -> io::Result<ExitStatus> {
    let app = super::solid_app::solid_app_path()?;
    run_serve(options, &app)
}

fn validate_app_path(app: &Path) -> io::Result<()> {
    if !app.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the Solid app path must be absolute (no PATH fallback)",
        ));
    }
    let meta = std::fs::metadata(app)?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the Solid app path is not a regular file",
        ));
    }
    if is_self(app) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to launch this CLI binary as the app (recursive self-launch)",
        ));
    }
    Ok(())
}

fn is_self(app: &Path) -> bool {
    if let Ok(current) = std::env::current_exe() {
        if same_path(app, &current) {
            return true;
        }
    }
    // Canonical compare when both sides resolve (catches symlinks).
    if let (Ok(a), Ok(b)) = (
        std::fs::canonicalize(app),
        std::env::current_exe().and_then(std::fs::canonicalize),
    ) {
        return a == b;
    }
    false
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
}

#[cfg(test)]
#[path = "tests/serve.rs"]
mod unit_tests;
