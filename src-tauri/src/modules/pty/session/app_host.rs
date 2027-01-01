use super::super::agent_detect::{local_host_name, Silence};
use super::super::shell_init;
#[cfg(unix)]
use super::pipeline::WAITER_STACK;
use super::*;
use crate::modules::agent_state;
use crate::modules::workspace::WorkspaceEnv;
#[cfg(unix)]
use std::thread;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};
use tyller_state::agents::reducer::SignalKind;

const AGENT_EVENT: &str = "tyller:agent-signal";
const NOTIFICATION_EVENT: &str = "tyller:terminal-notification";

pub(super) fn model_signal(transition: &Transition) -> (SignalKind, Option<&str>) {
    match transition {
        Transition::Started { agent } => (SignalKind::Started, Some(agent)),
        Transition::Working => (SignalKind::Working, None),
        Transition::Attention => (SignalKind::Attention, None),
        Transition::Finished => (SignalKind::Finished, None),
        Transition::Exited => (SignalKind::Exited, None),
        Transition::Quiet(since) => (SignalKind::Quiet(*since), None),
        Transition::Output => (SignalKind::Output, None),
    }
}

/// Tells once when Freebuff has printed nothing for long. It sleeps until that
/// can be true and ends with the first quiet period or with Freebuff; steady
/// output starts it again.
fn watch_silence(
    link: Arc<AgentLink>,
    run: u64,
    signal: impl Fn(Transition) + Send + Sync + 'static,
) {
    tauri::async_runtime::spawn(async move {
        loop {
            match link.look_for_quiet(run, agent_state::now_ms()) {
                Silence::Wait(ms) => tokio::time::sleep(Duration::from_millis(ms)).await,
                Silence::Quiet(since) => return signal(Transition::Quiet(since)),
                Silence::Ended => return,
            }
        }
    });
}

/// Looks twice, never more, at what a command the shell did not name runs in
/// the foreground. A shell without a local pty (SSH, terminal host) has no
/// group to look at.
#[cfg(unix)]
pub(super) fn look_for_agent(
    master: &Arc<Mutex<Option<Box<dyn MasterPty + Send>>>>,
    link: &Arc<AgentLink>,
    command: u64,
    signal: &Arc<dyn Fn(Transition) + Send + Sync>,
    wanted: fn(&str) -> bool,
) {
    let group = |master: &Mutex<Option<Box<dyn MasterPty + Send>>>| {
        master.lock().unwrap().as_ref()?.process_group_leader()
    };
    if group(master).is_none() {
        return;
    }
    // Weak: a closed terminal must not wait for this look.
    let (master, link, signal) = (Arc::downgrade(master), link.clone(), signal.clone());
    let spawned = thread::Builder::new()
        .name("tyller-pty-agent".into())
        .stack_size(WAITER_STACK)
        .spawn(move || {
            for wait in [200, 500] {
                thread::sleep(Duration::from_millis(wait));
                if !link.is_current_command(command) || link.is_armed() {
                    return;
                }
                let Some(master) = master.upgrade() else {
                    return;
                };
                let Some(agent) = group(&master)
                    .and_then(super::super::foreground::group_agent)
                    .filter(|agent| wanted(agent))
                else {
                    continue;
                };
                if link.arm_command(command) {
                    signal(Transition::Started { agent });
                }
                return;
            }
        });
    if let Err(error) = spawned {
        log::debug!("no look at the foreground command: {error}");
    }
}

#[allow(clippy::too_many_arguments)]
pub fn spawn(
    id: u32,
    app: AppHandle,
    owner: Arc<str>,
    hub: Hub,
    class: PresentationClass,
    cols: u16,
    rows: u16,
    cwd: Option<String>,
    workspace: WorkspaceEnv,
    blocks: bool,
    shell: Option<String>,
    control: Option<crate::modules::control::ShellControlEnv>,
    colors: Option<TerminalColors>,
    pane_id: Option<u32>,
    tab_id: Option<u32>,
    native_vt: bool,
) -> Result<Arc<Session>, String> {
    let mut host = app_host(
        id, app, owner, hub, class, cols, rows, blocks, colors, pane_id, tab_id, native_vt,
    )?;
    if !workspace.is_local() {
        host.local_host = None;
    }
    spawn_with(
        host,
        PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        },
        move || shell_init::build_command(cwd, workspace, blocks, shell, control),
    )
}

/// A worker starts without a shell, so no command line names it. An agent with
/// hooks reports itself; Freebuff has none and is named here. `armed` was
/// decided before the start, so an end in between is not missed.
pub(in crate::modules::pty) fn name_worker(
    session: &Session,
    armed: bool,
    signal: &Arc<dyn Fn(Transition) + Send + Sync>,
) {
    session.is_agent.store(true, Ordering::Release);
    if armed {
        signal(Transition::Started {
            agent: "freebuff".into(),
        });
        return;
    }
    // A script with another name can start it.
    #[cfg(unix)]
    look_for_agent(&session.master, &session.link, 0, signal, |agent| {
        agent == "freebuff"
    });
    #[cfg(not(unix))]
    let _ = session;
}

fn tell(app: &AppHandle, id: u32, link: &AgentLink, transition: &Transition) {
    let (kind, agent) = model_signal(transition);
    agent_state::signal(app, id, kind, agent, link);
}

/// Everything a terminal of this app needs besides its shell: agent and
/// notification events, the open commit and the reap. Shared by local
/// shells and shells held by the terminal host.
#[allow(clippy::too_many_arguments)]
pub(in crate::modules::pty) fn app_host(
    id: u32,
    app: AppHandle,
    owner: Arc<str>,
    hub: Hub,
    class: PresentationClass,
    cols: u16,
    rows: u16,
    blocks: bool,
    colors: Option<TerminalColors>,
    pane_id: Option<u32>,
    tab_id: Option<u32>,
    native_vt: bool,
) -> Result<Host, String> {
    let colors = colors.or_else(|| {
        *app.try_state::<super::super::PtyState>()?
            .last_colors
            .lock()
            .unwrap()
    });
    #[cfg(feature = "native-vt")]
    let native = if native_vt {
        Some(init_native(|| {
            let mut native = NativeModel::new(cols, rows, colors, blocks)?;
            let app = app.clone();
            let owner = owner.clone();
            native.terminal.set_clipboard_writer(move |text| {
                super::super::native::write_clipboard(&app, &owner, text)
            });
            Ok(native)
        })?)
    } else {
        None
    };
    #[cfg(not(feature = "native-vt"))]
    {
        let _ = (cols, rows, blocks);
        if native_vt {
            return Err(native_init_error("support is unavailable in this build"));
        }
    }
    let emitter = app.clone();
    let agent_exited_emitter = app.clone();
    let registrar = app.clone();
    let link = AgentLink::new();
    let signal_link = link.clone();
    let notifier = app.clone();
    let notice_owner = owner.clone();
    let mover = app.clone();
    let closer = app.clone();
    let closed = AtomicBool::new(false);
    let close_agent = Arc::new(move || {
        if !closed.swap(true, Ordering::AcqRel) {
            agent_state::pty_closed(&closer, id);
        }
    });
    Ok(Host {
        id,
        owner,
        hub,
        class,
        signal: Arc::new(move |transition| {
            tell(&emitter, id, &signal_link, &transition);
            let freebuff = match &transition {
                Transition::Started { agent } => agent == "freebuff",
                Transition::Output => true,
                _ => false,
            };
            if let Some(run) = freebuff
                .then(|| signal_link.watch_freebuff(agent_state::now_ms()))
                .flatten()
            {
                let (app, link) = (emitter.clone(), signal_link.clone());
                watch_silence(signal_link.clone(), run, move |quiet| {
                    tell(&app, id, &link, &quiet)
                });
            }
            let _ = emitter.emit(AGENT_EVENT, transition.into_signal(id));
        }),
        agent_exited: Arc::new(move |pty_id| {
            if !crate::modules::workspace_state::session_ending() {
                if let Some(service) = agent_exited_emitter
                    .try_state::<crate::modules::workspace_state::WorkspaceService>(
                ) {
                    service.set_leaf_session(&agent_exited_emitter, pty_id, None);
                }
            }
        }),
        notify: Arc::new(move |notification| {
            let target = notice_owner.as_ref();
            let _ = match notification {
                TerminalNotice::Attention(note) => {
                    notifier.emit_to(target, NOTIFICATION_EVENT, note)
                }
                TerminalNotice::Progress(value) => {
                    notifier.emit_to(target, "tyller:terminal-progress", (id, value))
                }
            };
        }),
        cwd: Arc::new(move |cwd| {
            let service = mover.try_state::<crate::modules::workspace_state::WorkspaceService>();
            match (pane_id, service) {
                (Some(leaf), Some(service)) => service.record_pane_cwd(&mover.state(), leaf, cwd),
                _ => false,
            }
        }),
        local_host: Some(local_host_name()),
        pane_id,
        link,
        close_agent: Some(close_agent),
        commit_open: Some(Box::new(move |session| {
            registrar
                .state::<super::super::PtyState>()
                .finish_open(id, session, || {
                    agent_state::pty_opened(&registrar, id, &session.owner, pane_id, tab_id);
                })
        })),
        reap: Box::new(move || {
            if let Some(state) = app.try_state::<super::super::PtyState>() {
                if let Some(s) = state.take(id) {
                    drop_session(s);
                }
            }
        }),
        colors,
        #[cfg(feature = "native-vt")]
        native,
    })
}

#[cfg(feature = "native-vt")]
pub(super) fn init_native(
    init: impl FnOnce() -> Result<NativeModel, String>,
) -> Result<NativeModel, String> {
    catch_native(init)
        .map_err(native_init_error)?
        .map_err(native_init_error)
}

fn native_init_error(error: impl std::fmt::Display) -> String {
    format!("{NATIVE_INIT_FAILURE} {error}")
}
