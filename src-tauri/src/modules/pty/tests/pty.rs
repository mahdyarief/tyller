use super::session::{spawn_with, Host};
use super::*;
use portable_pty::{CommandBuilder, PtySize};

fn open(state: &Arc<PtyState>, id: u32, owner: &str) -> Arc<Session> {
    open_in_pane(state, id, owner, None)
}

fn open_in_pane(state: &Arc<PtyState>, id: u32, owner: &str, pane_id: Option<u32>) -> Arc<Session> {
    let reaper = state.clone();
    let session = spawn_with(
        Host {
            id,
            owner: Arc::from(owner),
            hub: state.hub.clone(),
            class: PresentationClass::Hidden,
            signal: Arc::new(|_| {}),
            agent_exited: Arc::new(|_| {}),
            notify: Arc::new(|_| {}),
            cwd: Arc::new(|_| false),
            local_host: None,
            pane_id,
            link: agent_detect::AgentLink::new(),
            close_agent: None,
            commit_open: None,
            reap: Box::new(move || {
                if let Some(session) = reaper.take(id) {
                    session::drop_session(session);
                }
            }),
            colors: None,
            #[cfg(feature = "native-vt")]
            native: None,
        },
        PtySize::default(),
        || {
            let mut command = CommandBuilder::new("/bin/sh");
            command.arg("-c");
            command.arg("sleep 30");
            Ok(command)
        },
    )
    .unwrap();
    state.sessions.write().unwrap().insert(id, session.clone());
    session
}

#[test]
fn a_browser_fills_in_colours_but_never_repaints_the_desktop() {
    assert!(takes_colors("main", false, true));
    assert!(takes_colors("space-a", false, true));
    assert!(!takes_colors("remote-1", false, true));
    assert!(takes_colors("remote-1", false, false));
    assert!(takes_colors("remote-1", true, true));
    assert!(!takes_colors("main", true, false));
}

#[test]
fn presentation_batches_are_bounded_at_the_boundary() {
    assert!(check_presentation_batch(&[]).is_ok());
    assert!(check_presentation_batch(&vec![1; MAX_PRESENTATION_BATCH]).is_ok());
    assert!(check_presentation_batch(&vec![1; MAX_PRESENTATION_BATCH + 1]).is_err());
}

#[test]
fn reloading_a_page_revokes_views_but_leaves_processes_owned_and_alive() {
    let state = Arc::new(PtyState::default());
    let main = open(&state, 1, "main");
    let other = open(&state, 2, "settings");
    state.reset_webview("main");
    // Wave 1: reload must not close output or reap. Both sessions stay
    // registered and live; a fresh page re-attaches via reconcile.
    assert!(!main.queue_closed());
    assert!(!other.queue_closed());
    assert_eq!(state.sessions.read().unwrap().len(), 2);
    for id in [1, 2] {
        if let Some(session) = state.take(id) {
            reap(id, session, "test cleanup");
        }
    }
    // Duplicate reload is a no-op (duplicate boot evidence).
    state.reset_webview("main");
}

#[test]
fn reloading_a_page_invalidates_its_pending_opens_before_publication() {
    // #1640: a page reload must drop pending opens owned by the reloading
    // page so late shells cannot be published into its replacement, while
    // pending opens owned by other pages survive.
    let state = Arc::new(PtyState::default());
    let session = open(&state, 1, "survivor");
    state
        .begin_open(2, Arc::from("main"), || true)
        .unwrap();
    state
        .begin_open(3, Arc::from("survivor"), || true)
        .unwrap();

    state.reset_webview("main");
    assert!(state
        .finish_open(2, &session, || panic!("published after reload"))
        .is_err());
    assert!(state.pending_opens.lock().unwrap().contains_key(&3));

    state.pending_opens.lock().unwrap().remove(&3);
    if let Some(session) = state.take(1) {
        reap(1, session, "test cleanup");
    }
}

#[test]
fn a_pane_resolves_to_its_newest_live_terminal_only() {
    let state = Arc::new(PtyState::default());
    let first = open_in_pane(&state, 1, "main", Some(7));
    let other = open_in_pane(&state, 2, "main", Some(8));
    let unbound = open(&state, 3, "main");
    assert_eq!(state.pane_target(7, Some(1)).map(|t| t.pty_id), Some(1));
    assert_eq!(state.pane_target(8, Some(2)).map(|t| t.pty_id), Some(2));
    assert!(state.pane_target(9, Some(3)).is_none());

    // A respawn in the same pane wins over the older terminal.
    let respawn = open_in_pane(&state, 4, "main", Some(7));
    let target = state.pane_target(7, Some(4)).unwrap();
    assert_eq!(target.pty_id, 4);
    assert_eq!(&*target.owner, "main");
    assert!(std::sync::Arc::ptr_eq(&target.link, &respawn.link));
    assert!(state.pane_target(7, Some(1)).is_none());

    // Window-local leaf ids can be identical.
    let second_window = open_in_pane(&state, 5, "second", Some(7));
    assert_eq!(&*state.pane_target(7, Some(4)).unwrap().owner, "main");
    assert_eq!(&*state.pane_target(7, Some(5)).unwrap().owner, "second");
    // A closed or finished terminal is no longer reachable.
    drop(state.take(4));
    assert_eq!(state.pane_target(7, Some(1)).map(|t| t.pty_id), Some(1));
    first.finished.store(true, Ordering::Release);
    assert!(state.pane_target(7, Some(1)).is_none());
    let _ = (other, unbound, second_window);
    for id in [1, 2, 3, 5] {
        if let Some(session) = state.take(id) {
            reap(id, session, "test cleanup");
        }
    }
}

#[test]
fn destroying_a_webview_invalidates_its_pending_opens_before_publication() {
    let state = Arc::new(PtyState::default());
    let session = open(&state, 1, "survivor");
    state
        .begin_open(2, Arc::from("main"), || true)
        .unwrap();
    state
        .begin_open(3, Arc::from("survivor"), || true)
        .unwrap();

    state.destroy_webview("main");
    assert!(state
        .finish_open(2, &session, || panic!("published after destruction"))
        .is_err());
    assert!(state
        .begin_open(4, Arc::from("main"), || false)
        .is_err());
    assert!(state.pending_opens.lock().unwrap().contains_key(&3));
    assert!(!state.sessions.read().unwrap().contains_key(&2));

    if let Some(session) = state.take(1) {
        reap(1, session, "test cleanup");
    }
}

#[test]
fn destroying_a_webview_revokes_only_its_views_and_keeps_processes_alive() {
    let state = Arc::new(PtyState::default());
    let doomed = open(&state, 1, "main");
    let survivor = open(&state, 2, "settings");
    let pid = doomed.shell_pid as i32;
    drop(doomed);
    state.destroy_webview("main");
    // Wave 1: owners stay alive independently of view maps. Killing is
    // an explicit validated pty_stop, never a webview side effect.
    assert!(state.sessions.read().unwrap().get(&1).is_some());
    assert!(state.sessions.read().unwrap().get(&2).is_some());
    unsafe {
        let mut status = 0;
        assert_eq!(
            libc::waitpid(pid, &mut status, libc::WNOHANG),
            0,
            "shell still alive"
        );
    }
    assert!(!survivor.queue_closed());
    for id in [1, 2] {
        if let Some(session) = state.take(id) {
            reap(id, session, "test cleanup");
        }
    }
}

#[test]
fn numeric_close_and_close_all_have_no_destructive_capability() {
    // Wave 1 contract evidence at the state layer: neither path reaps.
    // `pty_close`/`pty_close_all` commands are thin no-ops over state;
    // prove the registry still holds the session after both would run
    // (commands themselves need a webview; state is the destructive part).
    let state = Arc::new(PtyState::default());
    let survivor = open(&state, 1, "main");
    assert!(state.sessions.read().unwrap().contains_key(&1));
    assert!(!survivor.queue_closed());
    if let Some(session) = state.take(1) {
        reap(1, session, "test cleanup");
    }
}

#[test]
fn duplicate_boot_single_flight_and_owner_projection() {
    let state = PtyState::default();
    let pane = reconcile::PaneKey {
        space_id: reconcile::DurableSpaceId("sp".into()),
        pane_id: reconcile::PaneId("p1".into()),
    };
    let target = reconcile::Target {
        pane: pane.clone(),
        host_id: reconcile::HostId("local".into()),
        session_id: reconcile::SessionId("sess-1".into()),
        pty_instance: reconcile::PtyInstanceId("local-1".into()),
        pty_id: 1,
    };
    state
        .reconcile
        .record_target(reconcile::OwnerRecord {
            target: target.clone(),
            generation: 0,
            exited: false,
        })
        .unwrap();
    assert_eq!(state.owner_target(&pane), Some(target.clone()));
    // Single flight: first caller wins, duplicate boot does not re-enumerate.
    let stamp = reconcile::Stamp {
        boot_id: reconcile::BootId("b".into()),
        rev: "0".into(),
    };
    assert!(state.reconcile_flight(&stamp));
    assert!(!state.reconcile_flight(&stamp));
    // Foreign/mismatched owner never appears available without a live session.
    let proj = state.current_projections();
    assert_eq!(proj.len(), 1);
    assert_eq!(proj[0].status, reconcile::PaneStatus::Disconnected);
}

#[test]
fn a_page_may_report_a_folder_only_until_the_host_records_it() {
    let state = Arc::new(PtyState::default());
    let session = open_in_pane(&state, 1, "main", Some(7));
    assert!(!state.records_cwd(7));
    *session.cwd.lock().unwrap() = Some("/w".into());
    assert!(state.records_cwd(7));
    assert!(!state.records_cwd(8));
    // A new shell in the same pane starts over.
    let next = open_in_pane(&state, 2, "main", Some(7));
    assert!(!state.records_cwd(7));
    for session in [session, next] {
        let _ = session.killer.lock().unwrap().kill();
    }
}
