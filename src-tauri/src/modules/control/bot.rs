//! The only peer is a host-launched bundled bridge. Its stdin becomes MCP
//! only after the fixed-size prelude. No listener or descriptor file.
use super::*;
use crate::modules::workspace_state::coordinator_bot::grant;
use std::{
    os::{fd::OwnedFd, unix::net::UnixStream},
    process::{Child, Command, Stdio},
    sync::atomic::AtomicU64,
};
use tyller_control_protocol::bot;

fn command(path: &Path, peer: UnixStream) -> Command {
    let mut cmd = Command::new(path);
    cmd.env_clear()
        .env(bot::MODE, "1")
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::from(OwnedFd::from(peer)));
    cmd
}

pub(crate) fn executable(app: &tauri::AppHandle) -> Option<PathBuf> {
    // Only the bundled CLI may receive the proof. Never search PATH for it.
    let cli = app.try_state::<ControlState>()?.cli_path()?;
    if !Path::new(&cli).is_absolute() {
        return None;
    }
    crate::modules::lsp::resolve_binary_in(&cli, None)
}

pub(crate) fn launch(app: &tauri::AppHandle, proof: &[u8; 32]) -> Result<Child, String> {
    let fail = "engine_bridge_failed";
    let cli = executable(app).ok_or("engine_bridge_missing")?;
    let (mut socket, peer) = UnixStream::pair().map_err(|_| fail)?;
    socket
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(|_| fail)?;
    socket
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|_| fail)?;
    let mut child = command(&cli, peer)
        .spawn()
        .map_err(|_| "engine_bridge_spawn")?;
    let start = || -> Result<(), String> {
        child
            .stdin
            .as_mut()
            .ok_or(fail)?
            .write_all(proof)
            .map_err(|_| fail)?;
        let mut returned = [0; 32];
        socket.read_exact(&mut returned).map_err(|_| fail)?;
        if &returned != proof {
            return Err(fail.into());
        }
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let identity = grant::exchange(app, &returned, NEXT.fetch_add(1, Ordering::Relaxed))
            .map_err(|_| "engine_grant_failed")?;
        returned.fill(0);
        bot::send(&mut socket, &grant::operations(&identity)).map_err(|_| fail)?;
        let app = app.clone();
        thread::Builder::new()
            .name("tyller-bot-bridge".into())
            .spawn(move || {
                let mut socket = BufReader::new(socket);
                loop {
                    match socket.fill_buf() {
                        Ok([]) => break,
                        Ok(_) => {}
                        Err(e)
                            if matches!(
                                e.kind(),
                                std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock
                            ) =>
                        {
                            if grant::operations(&identity).is_empty() {
                                break;
                            }
                            continue;
                        }
                        Err(_) => break,
                    }
                    let Ok(call) = bot::receive(&mut socket) else {
                        break;
                    };
                    let response = grant::dispatch(&app, &identity, call, &|| {
                        use std::os::fd::AsRawFd;
                        let mut fd = libc::pollfd {
                            fd: socket.get_ref().as_raw_fd(),
                            events: 0,
                            revents: 0,
                        };
                        #[cfg(target_os = "linux")]
                        {
                            fd.events = libc::POLLRDHUP;
                        }
                        // SAFETY: socket is borrowed for this call, poll receives one valid entry.
                        unsafe { libc::poll(&mut fd, 1, 0) == 0 }
                    })
                    .map_err(public_error);
                    if bot::send(socket.get_mut(), &response).is_err() {
                        break;
                    }
                }
            })
            .map_err(|_| fail)?;
        Ok(())
    };
    if let Err(error) = start() {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

// Never pass arbitrary host, path or process errors over MCP.
fn public_error(reason: String) -> String {
    match reason.as_str() {
        "replace_only" => "invalid_request:this tool only replaces an existing file".into(),
        "mindmap_invalid" => "invalid_request:provide a short title and Markdown headings or nested bullets".into(),
        "mindmap_limit" => "invalid_request:mind maps support 500 nodes and 100,000 characters including the title".into(),
        "mindmap_duplicate" => "limit:only one mind map per turn".into(),
        "mindmap_unavailable" => "not_granted:cannot create a mind map here. A writable local Space is required, SSH is unsupported.".into(),
        "effect_uncertain"
        | "request_conflict"
        | "memory_invalid"
        | "memory_conflict"
        | "memory_forgotten"
        | "memory_secret"
        | "memory_review_required"
        | "memory_unavailable"
        | "not_found"
        | "ambiguous_name"
        | "worker_running"
        | "task_closed"
        | "rate_limited"
        | "question_pending"
        | "stale_context"
        | "invalid_params"
        | "direct actions are not available on this machine" => reason,
        _ if reason.starts_with("stale_context:{") && reason.len() < 256 => reason,
        _ if reason.starts_with("list_too_large:") => reason,
        _ => "permission_denied".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    #[test]
    fn tool_errors_explain_limits_without_echoing_private_paths() {
        assert!(public_error("replace_only".into()).contains("only replaces an existing file"));
        assert!(public_error("mindmap_unavailable".into()).contains("SSH"));
        assert_eq!(
            public_error("replace_only:/private/.env".into()),
            "permission_denied"
        );
        assert_eq!(
            public_error("mindmap_invalid:private".into()),
            "permission_denied"
        );
    }
    #[test]
    fn only_private_stdin_receives_prelude() {
        let dir = tempfile::tempdir().unwrap();
        let fake = dir.path().join("fake");
        std::fs::write(&fake,b"#!/bin/sh\n[ \"$#\" = 1 ] && [ \"$1\" = mcp ] && [ \"$TYLLER_PRIVATE_MCP\" = 1 ] && [ -z \"$CARGO_TARGET_DIR\" ] || exit 1\nIFS= read -r frame || exit 1\n[ \"$frame\" = synthetic ] || exit 1\nprintf ok >&2\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o700)).unwrap();
        let (mut socket, peer) = UnixStream::pair().unwrap();
        let mut child = command(&fake, peer).spawn().unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"synthetic\n")
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success() && output.stdout.is_empty());
        let mut reply = String::new();
        socket.read_to_string(&mut reply).unwrap();
        assert_eq!(reply, "ok");
    }
}
