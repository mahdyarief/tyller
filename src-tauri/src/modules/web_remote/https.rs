//! Optional HTTPS through `tailscale serve`.
//!
//! Tailscale terminates TLS on 443 and proxies to the loopback listener, so the
//! browser gets a real certificate and the cookie can be `Secure`. Tyller only
//! configures serve when nothing else has: a serve config it did not create is
//! left untouched, and stopping takes only its own mount away.

use std::ffi::OsStr;
use std::process::{Command, Output, Stdio};
use std::time::Duration;

use crate::modules::proc::capture::{self, Limits};

/// The HTTPS port `tailscale serve` listens on.
pub const HTTPS_PORT: u16 = 443;

/// A stuck tailscaled never answers; a caller must be able to ask again.
const STATUS_TIMEOUT: Duration = Duration::from_secs(30);

const TAILSCALE: &str = "tailscale";

/// Runs the CLI off the async runtime: it is a short, blocking call.
async fn tailscale(program: &OsStr, args: &[&str]) -> Result<Output, String> {
    let program = program.to_os_string();
    let owned: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    tauri::async_runtime::spawn_blocking(move || {
        Command::new(program)
            .args(&owned)
            .output()
            .map_err(|error| format!("Could not run tailscale: {error}"))
    })
    .await
    .map_err(|error| format!("tailscale task failed: {error}"))?
}

fn failure(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if text.is_empty() {
        format!("tailscale exited with {}", output.status)
    } else {
        text
    }
}

/// Whether a serve configuration for port 443 alone conflicts with Tyller.
/// TCP/Web entries for other ports (e.g. an unrelated 18080 serve) are
/// ignored: they coexist with the 443 mount and are never touched.
pub fn serve_conflict(status_json: &str, ours: &[&str]) -> bool {
    let Ok(json) = serde_json::from_str::<serde_json::Value>(status_json) else {
        return false;
    };
    // Tyller's own mount from an earlier run (a restart never releases it) is
    // not a conflict: HTTPS on 443 whose every handler proxies to one of `ours`.
    let https_port = HTTPS_PORT.to_string();
    let suffix = format!(":{https_port}");
    let web = json.get("Web").and_then(|value| value.as_object());
    if let Some(web) = web.filter(|web| !web.is_empty()) {
        // Only 443 entries matter; other ports' sites are left alone.
        return web
            .iter()
            .filter(|(host, _)| host.as_str().ends_with(&suffix))
            .any(|(_, site)| {
                let handlers = site.get("Handlers").and_then(|value| value.as_object());
                handlers.is_none_or(|handlers| {
                    handlers.is_empty()
                        || handlers.values().any(|handler| {
                            handler
                                .get("Proxy")
                                .and_then(|p| p.as_str())
                                .is_none_or(|proxy| !ours.contains(&proxy))
                        })
                })
            });
    }
    // No Web entries: only a 443 TCP listener conflicts. Other ports do not.
    json.get("TCP")
        .and_then(|value| value.as_object())
        .is_some_and(|tcp| tcp.contains_key(&https_port))
}

/// The MagicDNS host if port 443 already proxies `/` to one of `ours` for
/// exactly this host. Adoption is read-only: caller must not modify or
/// release 443 (or any other port).
pub fn verified_existing_proxy(
    status_json: &str,
    magic_dns_host: &str,
    ours: &[&str],
) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(status_json).ok()?;
    let tcp = json.get("TCP")?.as_object()?;
    if !tcp.contains_key(&HTTPS_PORT.to_string()) {
        return None;
    }
    let web = json.get("Web")?.as_object()?;
    let site = web.get(&format!("{magic_dns_host}:{HTTPS_PORT}"))?;
    let handlers = site.get("Handlers")?.as_object()?;
    let root = handlers.get("/")?.get("Proxy")?.as_str()?;
    if !ours.contains(&root) {
        return None;
    }
    // Every other handler on 443 must also be ours, else this is not a
    // proxy Tyller may adopt wholesale.
    if handlers.values().any(|handler| {
        handler
            .get("Proxy")
            .and_then(|p| p.as_str())
            .is_none_or(|proxy| !ours.contains(&proxy))
    }) {
        return None;
    }
    Some(magic_dns_host.to_string())
}

/// Outcome of [`claim`]: either Tyller created the mount (and may release
/// it), or it adopted a pre-existing read-only proxy (never release).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClaimOutcome {
    Claimed,
    AdoptedReadOnly,
}

/// `Self.DNSName` from `tailscale status --json`, without its trailing dot.
pub fn parse_magic_dns(status_json: &str) -> Option<String> {
    let json: serde_json::Value = serde_json::from_str(status_json).ok()?;
    let name = json.get("Self")?.get("DNSName")?.as_str()?;
    let name = name.trim_end_matches('.');
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

/// This machine's MagicDNS name, which is what the browser opens.
pub async fn magic_dns() -> Result<String, String> {
    magic_dns_from(TAILSCALE.as_ref(), STATUS_TIMEOUT).await
}

async fn magic_dns_from(program: &OsStr, timeout: Duration) -> Result<String, String> {
    let program = program.to_os_string();
    let status = tauri::async_runtime::spawn_blocking(move || {
        capture::run(
            Command::new(program)
                .args(["status", "--json"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped()),
            timeout,
            Limits {
                stdout: 16 * 1024 * 1024,
                stderr: 64 * 1024,
                stop_on_stdout_cap: false,
            },
        )
        .map_err(|error| format!("Could not run tailscale: {error}"))
    })
    .await
    .map_err(|error| format!("tailscale task failed: {error}"))??;
    if status.timed_out {
        return Err("Tailscale did not answer in time.".to_string());
    }
    if status.exit_code != Some(0) {
        let text = String::from_utf8_lossy(&status.stderr).trim().to_string();
        return Err(if text.is_empty() {
            "tailscale status failed.".to_string()
        } else {
            text
        });
    }
    parse_magic_dns(&String::from_utf8_lossy(&status.stdout))
        .ok_or_else(|| "Tailscale did not report a DNS name for this machine.".to_string())
}

/// Claims `https://<magic dns>/` for the listener behind `target`, or adopts
/// an existing verified 443 proxy to `target` read-only. Refuses when the
/// 443 configuration belongs to something else. Entries for other ports
/// never block adoption and are never modified.
/// `ours` are the targets Tyller itself may have mounted before (this one, and
/// the loopback address older builds used).
pub async fn claim(
    target: &str,
    magic_dns_host: &str,
    ours: &[&str],
) -> Result<ClaimOutcome, String> {
    claim_with(TAILSCALE.as_ref(), target, magic_dns_host, ours).await
}

async fn claim_with(
    program: &OsStr,
    target: &str,
    magic_dns_host: &str,
    ours: &[&str],
) -> Result<ClaimOutcome, String> {
    let status = tailscale(program, &["serve", "status", "--json"]).await?;
    if status.status.success() {
        let text = String::from_utf8_lossy(&status.stdout);
        if verified_existing_proxy(&text, magic_dns_host, ours).is_some() {
            return Ok(ClaimOutcome::AdoptedReadOnly);
        }
        if serve_conflict(&text, ours) {
            return Err(
                "Tailscale serve is already configured on this machine. Remove it first."
                    .to_string(),
            );
        }
    }
    let port = format!("--https={HTTPS_PORT}");
    let served = tailscale(program, &["serve", "--bg", &port, target]).await?;
    if !served.status.success() {
        return Err(failure(&served));
    }
    Ok(ClaimOutcome::Claimed)
}

/// Removes only the mount Tyller itself claimed. Never call for an adopted
/// read-only proxy: that would release a 443 Tyller did not create.
pub async fn release() -> Result<(), String> {
    let port = format!("--https={HTTPS_PORT}");
    let output = tailscale(TAILSCALE.as_ref(), &["serve", &port, "off"]).await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failure(&output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_status_has_nothing_to_conflict_with() {
        assert!(!serve_conflict("{}", OURS));
        assert!(!serve_conflict(r#"{"Web":{},"TCP":{}}"#, OURS));
        assert!(!serve_conflict("not json", OURS));
    }

    #[test]
    fn any_existing_443_handler_is_a_conflict_other_ports_are_not() {
        assert!(serve_conflict(
            r#"{"Web":{"box.tail1.ts.net:443":{"Handlers":{}}}}"#,
            OURS
        ));
        assert!(serve_conflict(r#"{"TCP":{"443":{"HTTPS":true}}}"#, OURS));
        assert!(serve_conflict(
            r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"box.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3000"}}}}}"#,
            OURS
        ));
        // An extra TCP port beside our own 443 proxy no longer conflicts:
        // other ports coexist and are never touched.
        assert!(!serve_conflict(
            r#"{"TCP":{"443":{"HTTPS":true},"8443":{"HTTPS":true}},"Web":{"box.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:18761"}}}}}"#,
            OURS
        ));
        // But a foreign 443 proxy still conflicts even with other ports present.
        assert!(serve_conflict(
            r#"{"TCP":{"443":{"HTTPS":true},"8443":{"HTTPS":true}},"Web":{"box.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3000"}}}}}"#,
            OURS
        ));
    }

    const OURS: &[&str] = &["http://100.64.0.1:18761", "http://127.0.0.1:18761"];

    #[test]
    fn tyller_s_own_mount_from_an_earlier_run_is_not_a_conflict() {
        assert!(!serve_conflict(
            r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"box.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://100.64.0.1:18761"}}}}}"#,
            OURS
        ));
        assert!(!serve_conflict(
            r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"box.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:18761"}}}}}"#,
            OURS
        ));
    }

    #[test]
    fn unrelated_18080_does_not_block_adoption_of_verified_443() {
        // 443 proxies / to our bound-IP target for this exact MagicDNS host;
        // 18080 proxies elsewhere (e.g. keirouter). Must coexist.
        let status = r#"{"TCP":{"443":{"HTTPS":true},"18080":{"HTTPS":true}},"Web":{"devbox.tail1234ab.ts.net:443":{"Handlers":{"/":{"Proxy":"http://100.64.0.1:18761"}}},"devbox.tail1234ab.ts.net:18080":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:18080"}}}}}"#;
        assert!(!serve_conflict(status, OURS));
        assert_eq!(
            verified_existing_proxy(status, "devbox.tail1234ab.ts.net", OURS).as_deref(),
            Some("devbox.tail1234ab.ts.net")
        );
    }

    #[test]
    fn unrelated_18080_alone_is_not_a_conflict() {
        let status = r#"{"TCP":{"18080":{"HTTPS":true}},"Web":{"devbox.tail1234ab.ts.net:18080":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:18080"}}}}}"#;
        assert!(!serve_conflict(status, OURS));
        assert_eq!(
            verified_existing_proxy(status, "devbox.tail1234ab.ts.net", OURS),
            None
        );
    }

    #[test]
    fn verified_existing_proxy_requires_exact_host_and_our_target() {
        // Wrong target, wrong host, missing 443, or mixed handlers: no adopt.
        let wrong_target = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"devbox.tail1234ab.ts.net:443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:3000"}}}}}"#;
        assert_eq!(
            verified_existing_proxy(wrong_target, "devbox.tail1234ab.ts.net", OURS),
            None
        );
        assert!(serve_conflict(wrong_target, OURS));
        let wrong_host = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"other.tail1.ts.net:443":{"Handlers":{"/":{"Proxy":"http://100.64.0.1:18761"}}}}}"#;
        assert_eq!(
            verified_existing_proxy(wrong_host, "devbox.tail1234ab.ts.net", OURS),
            None
        );
        let mixed = r#"{"TCP":{"443":{"HTTPS":true}},"Web":{"devbox.tail1234ab.ts.net:443":{"Handlers":{"/":{"Proxy":"http://100.64.0.1:18761"},"/x":{"Proxy":"http://127.0.0.1:3000"}}}}}"#;
        assert_eq!(
            verified_existing_proxy(mixed, "devbox.tail1234ab.ts.net", OURS),
            None
        );
    }

    #[test]
    fn reads_the_magic_dns_name_without_the_trailing_dot() {
        let status = r#"{"Self":{"DNSName":"box.tail1.ts.net."}}"#;
        assert_eq!(parse_magic_dns(status).as_deref(), Some("box.tail1.ts.net"));
        assert_eq!(parse_magic_dns(r#"{"Self":{}}"#), None);
        assert_eq!(parse_magic_dns("garbage"), None);
    }

    /// A stand-in for the tailscale command; the real one is never asked.
    #[cfg(unix)]
    fn stand_in(dir: &std::path::Path, script: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("tailscale");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[test]
    fn asks_the_status_command_and_gives_up_on_a_stuck_one() {
        let dir = tempfile::tempdir().unwrap();
        let ask = |script: &str, timeout| {
            let program = stand_in(dir.path(), script);
            tauri::async_runtime::block_on(magic_dns_from(program.as_ref(), timeout))
        };
        let long = Duration::from_secs(20);
        assert_eq!(
            ask(
                r#"[ "$*" = "status --json" ] && echo '{"Self":{"DNSName":"box.tail1.ts.net."}}'"#,
                long
            )
            .as_deref(),
            Ok("box.tail1.ts.net")
        );
        assert_eq!(
            ask("echo 'not logged in' >&2; exit 1", long),
            Err("not logged in".to_string())
        );
        assert_eq!(
            ask("exec sleep 30", Duration::from_millis(200)),
            Err("Tailscale did not answer in time.".to_string())
        );
        let missing = dir.path().join("none");
        assert!(tauri::async_runtime::block_on(magic_dns_from(missing.as_ref(), long)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_start_adopts_its_own_443_beside_another_served_port_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("asked");
        let mount = |proxy: &str| {
            format!(
                r#"echo "$*" >>'{}'
[ "$*" = "serve status --json" ] && echo '{{"TCP":{{"443":{{"HTTPS":true}},"18080":{{"HTTPS":true}}}},"Web":{{"box.tail1.ts.net:443":{{"Handlers":{{"/":{{"Proxy":"{proxy}"}}}}}},"box.tail1.ts.net:18080":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:18080"}}}}}}}}}}'"#,
                log.display()
            )
        };
        let start = |proxy: &str| {
            let program = stand_in(dir.path(), &mount(proxy));
            tauri::async_runtime::block_on(claim_with(
                program.as_ref(),
                OURS[0],
                "box.tail1.ts.net",
                OURS,
            ))
        };
        assert_eq!(start(OURS[0]), Ok(ClaimOutcome::AdoptedReadOnly));
        // Someone else's 443 is still refused, and left alone.
        assert!(start("http://127.0.0.1:3000").is_err());
        assert_eq!(
            std::fs::read_to_string(&log).unwrap(),
            "serve status --json\nserve status --json\n"
        );
    }
}
