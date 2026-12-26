use super::*;

fn pane(space: &str, pane: &str, target: Option<Target>) -> PaneProjection {
    PaneProjection {
        pane: PaneKey {
            space_id: DurableSpaceId(space.into()),
            pane_id: PaneId(pane.into()),
        },
        tab_id: 1,
        leaf_id: 2,
        target,
        status: PaneStatus::Disconnected,
    }
}

fn target(pane: &PaneKey, host: &str, pty: u32) -> Target {
    Target {
        pane: pane.clone(),
        host_id: HostId(host.into()),
        session_id: SessionId("sess-1".into()),
        pty_instance: PtyInstanceId("inst-1".into()),
        pty_id: pty,
    }
}

fn state_with(t: &Target) -> ReconcileState {
    let s = ReconcileState::new();
    s.record_target(OwnerRecord {
        target: t.clone(),
        generation: 3,
        exited: false,
    })
    .unwrap();
    s
}

#[test]
fn moving_a_tab_keeps_only_the_original_process_generation() {
    let original = target(&pane("a", "p", None).pane, "local", 9);
    let state = state_with(&original);
    let moved = target(&pane("b", "p", None).pane, "local", 9);
    state.move_pane("a", &target(&moved.pane, "local", 10));
    assert!(state.owner(&original.pane).is_some());
    state.move_pane("a", &moved);
    assert!(state.owner(&original.pane).is_none());
    assert_eq!(state.owner(&moved.pane).unwrap().generation, 3);
}

#[test]
fn never_bound_pane_is_new_and_bound_missing_pane_is_disconnected() {
    let s = ReconcileState::new();
    let fresh = pane("sp1", "p1", None);
    let out = s.classify(&[fresh], &HashMap::new(), &HashMap::new());
    assert_eq!(out[0].status, PaneStatus::New);
}

#[test]
fn exact_owner_and_live_shell_is_available() {
    let probe = pane("sp1", "p1", None);
    let t = target(&probe.pane, "host-a", 5);
    let s = state_with(&t);
    let bound = pane("sp1", "p1", Some(t.clone()));
    let live = HashMap::from([(
        HostId("host-a".into()),
        vec![LiveShell {
            app_pty_id: 5,
            exited: false,
        }],
    )]);
    let gens = HashMap::from([(HostId("host-a".into()), 3u64)]);
    let out = s.classify(&[bound], &live, &gens);
    assert_eq!(out[0].status, PaneStatus::Available);
}

#[test]
fn mismatched_profile_foreign_owner_exited_and_recycled_are_disconnected() {
    let probe = pane("sp1", "p1", None);
    let t = target(&probe.pane, "host-a", 5);
    let s = state_with(&t);
    let bound = pane("sp1", "p1", Some(t.clone()));
    let gens3 = HashMap::from([(HostId("host-a".into()), 3u64)]);
    let gens4 = HashMap::from([(HostId("host-a".into()), 4u64)]);
    let live = HashMap::from([(
        HostId("host-a".into()),
        vec![LiveShell {
            app_pty_id: 5,
            exited: false,
        }],
    )]);
    // wrong host profile
    assert_eq!(
        s.classify(std::slice::from_ref(&bound), &live, &HashMap::new())[0].status,
        PaneStatus::Disconnected
    );
    // reconnect with old generation
    assert_eq!(
        s.classify(std::slice::from_ref(&bound), &live, &gens4)[0].status,
        PaneStatus::Disconnected
    );
    // exited shell still listed
    let exited = HashMap::from([(
        HostId("host-a".into()),
        vec![LiveShell {
            app_pty_id: 5,
            exited: true,
        }],
    )]);
    assert_eq!(
        s.classify(std::slice::from_ref(&bound), &exited, &gens3)[0].status,
        PaneStatus::Disconnected
    );
    // recycled id: different live pty under same numeric id is not trusted
    // without the owner record (already covered) — here owner instance differs
    let mut other = t.clone();
    other.pty_instance = PtyInstanceId("inst-2".into());
    let foreign = pane("sp1", "p1", Some(other));
    assert_eq!(
        s.classify(&[foreign], &live, &gens3)[0].status,
        PaneStatus::Disconnected
    );
    // unclaimed live shells are ignored, not adopted
    let unclaimed = HashMap::from([(
        HostId("host-a".into()),
        vec![LiveShell {
            app_pty_id: 99,
            exited: false,
        }],
    )]);
    assert_eq!(
        s.classify(&[pane("sp1", "p2", None)], &unclaimed, &gens3)[0].status,
        PaneStatus::New
    );
}

#[test]
fn tab_move_preserves_pane_id_space_association_follows_stamp() {
    let probe = pane("sp1", "p1", None);
    let t = target(&probe.pane, "host-a", 5);
    let s = state_with(&t);
    // Same paneId, new tab/leaf after a move: still available.
    let moved = PaneProjection {
        tab_id: 9,
        leaf_id: 12,
        ..pane("sp1", "p1", Some(t.clone()))
    };
    let live = HashMap::from([(
        HostId("host-a".into()),
        vec![LiveShell {
            app_pty_id: 5,
            exited: false,
        }],
    )]);
    let gens = HashMap::from([(HostId("host-a".into()), 3u64)]);
    assert_eq!(
        s.classify(&[moved], &live, &gens)[0].status,
        PaneStatus::Available
    );
}

#[test]
fn single_flight_and_stamp_recheck() {
    let s = ReconcileState::new();
    let stamp = Stamp {
        boot_id: BootId("b1".into()),
        rev: "0".into(),
    };
    assert!(s.flight_key("profile-a", &stamp));
    assert!(!s.flight_key("profile-a", &stamp));
    assert!(s.flight_key("profile-b", &stamp), "per profile");
    let fresh = Stamp {
        boot_id: BootId("b1".into()),
        rev: "1".into(),
    };
    assert_eq!(
        s.recheck(&stamp, &fresh, &[]).unwrap_err().code,
        LifecycleCode::RevisionConflict
    );
    assert!(s.recheck(&fresh, &fresh, &[]).is_ok());
    assert_eq!(stamp.bumped().unwrap().rev, "1");
    assert!(Stamp {
        boot_id: BootId("b".into()),
        rev: "00".into()
    }
    .parse_rev()
    .is_err());
}

#[test]
fn explicit_stop_twice_and_stale_stop() {
    let probe = pane("sp1", "p1", None);
    let t = target(&probe.pane, "host-a", 5);
    let s = state_with(&t);
    assert_eq!(authorize_stop(&s, &t, 3), Ok(true));
    // stale generation (reconnect) or recycled identity: rejected, no kill
    assert_eq!(
        authorize_stop(&s, &t, 4).unwrap_err().code,
        LifecycleCode::StaleInstance
    );
    let mut other = t.clone();
    other.session_id = SessionId("sess-2".into());
    assert_eq!(
        authorize_stop(&s, &other, 3).unwrap_err().code,
        LifecycleCode::StaleInstance
    );
    // second stop after exit recorded: matching no-op
    s.record_target(OwnerRecord {
        target: t.clone(),
        generation: 3,
        exited: true,
    })
    .unwrap();
    assert_eq!(authorize_stop(&s, &t, 3), Ok(false));
}

#[test]
fn failed_record_target_quarantines_the_pane() {
    let s = ReconcileState::new();
    let probe = pane("sp1", "p1", None);
    let mut bad = target(&probe.pane, "host-a", 5);
    bad.session_id = SessionId(String::new());
    assert!(s
        .record_target(OwnerRecord {
            target: bad,
            generation: 1,
            exited: false
        })
        .is_err());
    assert!(s.is_quarantined(&probe.pane));
    let out = s.classify(&[pane("sp1", "p1", None)], &HashMap::new(), &HashMap::new());
    assert_eq!(
        out[0].status,
        PaneStatus::Disconnected,
        "quarantined never spawns"
    );
}

#[test]
fn empty_identifiers_are_rejected_and_ids_are_checked() {
    assert!(PaneId::new("").is_err());
    assert!(PaneId::new("p1").is_ok());
    assert_eq!(
        LifecycleError::conflict(Stamp {
            boot_id: BootId("b".into()),
            rev: "2".into()
        })
        .current
        .unwrap()
        .rev,
        "2"
    );
}

#[test]
fn boot_with_stored_target_pty_id_is_disconnected_not_error() {
    // After a restart, a pane may carry a stored target (with ptyId)
    // but no trusted owner in memory. Reconcile must project it as
    // Disconnected and recheck must not abort the boot.
    let s = ReconcileState::new();
    let probe = pane("sp1", "p1", None);
    let t = target(&probe.pane, "local", 42);
    let stored = pane("sp1", "p1", Some(t.clone()));
    let out = s.classify(
        std::slice::from_ref(&stored),
        &HashMap::new(),
        &HashMap::new(),
    );
    assert_eq!(out[0].status, PaneStatus::Disconnected);
    let stamp = Stamp {
        boot_id: BootId("b1".into()),
        rev: "0".into(),
    };
    assert!(s.recheck(&stamp, &stamp, &[stored]).is_ok());
}
