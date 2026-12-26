use super::super::{hosted_session, session, PresentationClass};
use super::*;
use crate::modules::control::ShellControlEnv;
use portable_pty::PtySize;
use tyller_remote_protocol::message::{PtyEvent as WireEvent, PtySpec};

/// What a new hosted shell needs from `pty_open`.
pub(in crate::modules::pty) struct Open {
    pub app: AppHandle,
    pub owner: Arc<str>,
    pub class: PresentationClass,
    pub cols: u16,
    pub rows: u16,
    pub cwd: Option<String>,
    pub blocks: bool,
    pub shell: Option<String>,
    pub control: Option<ShellControlEnv>,
    pub colors: Option<super::super::TerminalColors>,
    pub pane_id: Option<u32>,
    pub tab_id: Option<u32>,
    pub native_vt: bool,
}

/// The variables a hosted shell gets for the app's control server: the
/// same ones `shell_init` sets on a local shell (React passed the host's
/// socket instead, which nothing in the app follows).
fn control_env(control: Option<&ShellControlEnv>) -> Vec<(String, String)> {
    let Some(control) = control else {
        return Vec::new();
    };
    let Ok(config) = config() else {
        return Vec::new();
    };
    let address = config.spec.socket.with_file_name("control.sock");
    let mut env = vec![
        (
            "TYLLER_CONTROL_ADDR".to_string(),
            address.to_string_lossy().into_owned(),
        ),
        ("TYLLER_CONTROL_TOKEN".to_string(), control.token.clone()),
        ("TYLLER_PANE_ID".to_string(), control.pane_id.to_string()),
    ];
    if let Some(cli) = &control.cli_path {
        env.push(("TYLLER_CLI".to_string(), cli.clone()));
    }
    if let Some(bin_dir) = &control.cli_bin_dir {
        let path = std::env::var_os("PATH");
        let paths =
            std::iter::once(bin_dir.clone()).chain(path.iter().flat_map(std::env::split_paths));
        if let Ok(path) = std::env::join_paths(paths) {
            env.push(("PATH".to_string(), path.to_string_lossy().into_owned()));
        }
    }
    env
}

/// Tells the host which pty a pane token belongs to, over its control socket.
#[cfg(unix)]
fn grant(wire: u64, token: &str) {
    let Ok(config) = config() else {
        return;
    };
    let descriptor_path = config.spec.socket.with_file_name("control.json");
    let Ok(bytes) = std::fs::read(&descriptor_path) else {
        return;
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return;
    };
    let Some(host_token) = body.get("token").and_then(|value| value.as_str()) else {
        return;
    };
    let address = config.spec.socket.with_file_name("control.sock");
    use std::io::Write;
    let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&address) else {
        return;
    };
    let request = serde_json::json!({
        "protocol": 1,
        "id": "grant",
        "token": host_token,
        "method": "grant",
        "params": { "pty": wire, "token": token },
    });
    let _ = stream.write_all(format!("{request}\n").as_bytes());
    let _ = stream.flush();
}

/// Opens a shell in the host and runs it through the app's session, like
/// a local one. The host mints the id: `pending` (the local id `pty_open`
/// reserved) is re-keyed to the hosted app id, which is returned.
pub(in crate::modules::pty) fn open_remote(
    state: &PtyState,
    id: u32,
    host: &tyller_workspace_core::env::SshHost,
    request: Open,
) -> Result<u32, String> {
    let registry = crate::modules::remote::registry::global().ok_or("SSH unavailable")?;
    let lease = registry.lease(host).ok_or("SSH disconnected")?;
    let ws = &lease.client;
    let command = match request.shell.filter(|s| !s.is_empty()) {
        Some(path) if ws.shells().map_err(|e| e.to_string())?.contains(&path) => Some(vec![path]),
        Some(_) => return Err("Shell unavailable on this SSH host".into()),
        None => None,
    };
    let (wire, program, events) = ws
        .pty_open(PtySpec {
            cwd: request.cwd,
            cols: request.cols,
            rows: request.rows,
            command,
            env: vec![],
            blocks: request.blocks,
        })
        .map_err(|e| e.to_string())?;
    let result = (|| {
        if !registry.is_current(&lease) {
            return Err("SSH connection changed".into());
        }
        let mut owner = session::app_host(
            id,
            request.app,
            request.owner,
            state.hub.clone(),
            request.class,
            request.cols,
            request.rows,
            request.blocks,
            request.colors,
            request.pane_id,
            request.tab_id,
            request.native_vt,
        )?;
        let size = PtySize {
            cols: request.cols,
            rows: request.rows,
            pixel_width: 0,
            pixel_height: 0,
        };
        owner.local_host = None;
        let mut parts = hosted_session::parts(ws.clone(), wire, events, Vec::new(), size, program);
        parts.hosted = false;
        session::run(owner, parts, None).map(|_| id)
    })();
    if result.is_err() {
        let _ = ws.pty_close(wire);
    }
    result
}

pub(in crate::modules::pty) fn open(
    state: &PtyState,
    pending: u32,
    request: Open,
) -> Result<u32, String> {
    let ws = connection()?;
    let (wire, program, events) = ws
        .pty_open(PtySpec {
            cwd: request.cwd,
            cols: request.cols,
            rows: request.rows,
            command: request.shell.map(|shell| vec![shell]),
            env: control_env(request.control.as_ref()),
            blocks: request.blocks,
        })
        .map_err(|error| format!("the terminal host did not open a shell: {error}"))?;
    #[cfg(unix)]
    if let Some(control) = &request.control {
        grant(wire, &control.token);
    }
    let id = match hosted_ids::app_id(wire) {
        Ok(id) => id,
        Err(error) => {
            let _ = ws.pty_close(wire);
            return Err(error);
        }
    };
    let size = PtySize {
        cols: request.cols,
        rows: request.rows,
        pixel_width: 0,
        pixel_height: 0,
    };
    let host = session::app_host(
        id,
        request.app,
        request.owner,
        state.hub.clone(),
        request.class,
        request.cols,
        request.rows,
        request.blocks,
        request.colors,
        request.pane_id,
        request.tab_id,
        request.native_vt,
    )
    .inspect_err(|_| {
        let _ = ws.pty_close(wire);
    })?;
    if let Err(error) = state.rekey_open(pending, id) {
        let _ = ws.pty_close(wire);
        return Err(error);
    }
    if let Err(error) = session::run(
        host,
        hosted_session::parts(ws.clone(), wire, events, Vec::new(), size, program),
        None,
    ) {
        let _ = ws.pty_close(wire);
        // Hand the reservation back so the in-process fallback can use it.
        let _ = state.rekey_open(id, pending);
        return Err(error);
    }
    log::info!("pty opened in the terminal host id={id} wire={wire}");
    Ok(id)
}

/// Joins a shell the host already owns, from its replay log, as `owner`'s
/// terminal for `pane_id`. Already joined: nothing to do.
pub(crate) fn attach(
    state: &PtyState,
    app: &AppHandle,
    owner: &str,
    id: u32,
    pane_id: Option<u32>,
    tab_id: Option<u32>,
    blocks: bool,
) -> Result<(), String> {
    attach_inner(state, app, owner, id, (pane_id, tab_id), blocks, None)
}

pub(crate) fn attach_detached(
    state: &PtyState,
    app: &AppHandle,
    owner: &str,
    id: u32,
    target: (Option<u32>, Option<u32>),
    blocks: bool,
    identity: (u64, &str),
) -> Result<(), String> {
    let was_attached = state.session_handle(id).is_some();
    let result = attach_inner(state, app, owner, id, target, blocks, Some(identity));
    if result.is_err() && !was_attached {
        state.discard_hosted_session(id);
    }
    result
}

fn attach_inner(
    state: &PtyState,
    app: &AppHandle,
    owner: &str,
    id: u32,
    (pane_id, tab_id): (Option<u32>, Option<u32>),
    blocks: bool,
    detached_identity: Option<(u64, &str)>,
) -> Result<(), String> {
    let wire =
        hosted_ids::wire_id(id).ok_or_else(|| format!("terminal {id} is not a hosted terminal"))?;
    if state.session_handle(id).is_some() {
        return if detached_identity.is_some() {
            Err("terminal is already attached in this app".into())
        } else {
            Ok(())
        };
    }
    let ws = if detached_identity.is_some() {
        existing_connection()?
    } else {
        connection()?
    };
    if detached_identity.is_some() && !ws.session().has(CAP_HOST_DETACHED) {
        return Err("terminal host does not support safe detached sessions".into());
    }
    let owner: Arc<str> = Arc::from(owner);
    state.begin_open(id, owner.clone(), || true)?;
    let events = match ws.pty_attach_events(wire) {
        Ok(events) => events,
        Err(error) => {
            state.cancel_open(id);
            return Err(format!(
                "the terminal host did not attach terminal {id}: {error}"
            ));
        }
    };
    let attached = match detached_identity {
        Some((started_ms, instance)) => {
            ws.pty_attach_detached(wire, started_ms, instance.to_owned(), 0)
        }
        None => ws.pty_attach(wire, 0),
    };
    let snapshot = match attached {
        Ok(snapshot) => snapshot,
        Err(error) => {
            let _ = ws.pty_detach(wire);
            state.cancel_open(id);
            return Err(format!(
                "the terminal host did not replay terminal {id}: {error}"
            ));
        }
    };
    let first: Vec<u8> = snapshot
        .events
        .iter()
        .filter_map(|event| match event {
            WireEvent::Output { bytes } => Some(bytes.as_slice()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .concat();
    let _ = ws.pty_credit(wire, first.len() as u64);
    // The host dropped the front of its log, maybe inside a sequence.
    let first = match snapshot.truncated {
        true => first[super::super::queue::safe_start(&first)..].to_vec(),
        false => first,
    };
    let host = session::app_host(
        id,
        app.clone(),
        owner,
        state.hub.clone(),
        PresentationClass::default(),
        snapshot.cols,
        snapshot.rows,
        blocks,
        None,
        pane_id,
        tab_id,
        cfg!(feature = "native-vt"),
    );
    let size = PtySize {
        cols: snapshot.cols,
        rows: snapshot.rows,
        pixel_width: 0,
        pixel_height: 0,
    };
    let result = match host {
        // The parts' child detaches when the run fails; without them, say so here.
        Err(error) => {
            let _ = ws.pty_detach(wire);
            Err(error)
        }
        Ok(host) => session::run(
            host,
            hosted_session::parts(
                ws.clone(),
                wire,
                events,
                first,
                size,
                super::super::shell_init::detect_shell_name(),
            ),
            None,
        ),
    };
    state.cancel_open(id);
    result?;
    log::info!("pty attached in the terminal host id={id} wire={wire}");
    Ok(())
}

/// Lets go of every hosted shell this process shows, without ending any:
/// they keep running in the host for the next start.
pub(crate) fn detach_all(state: &PtyState) {
    let Some(ws) = CONNECTION.lock().unwrap().clone() else {
        return;
    };
    for id in state.pty_ids() {
        if let Some(wire) = hosted_ids::wire_id(id) {
            let _ = ws.pty_detach(wire);
        }
    }
}
