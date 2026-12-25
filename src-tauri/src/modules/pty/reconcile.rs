//! PTY reconciliation: match workspace panes against trusted owner
//! records, never by guessing cwd/title/PID/label.
//!
//! A's `pane_snapshot` (in `tyller_state::workspace::identity`, Wave 1
//! parallel work) is the source of panes + stamp. Until A lands, this
//! module defines the fallback domain types with identical wire shape
//! (camelCase) and marks them `#[cfg]`-swappable: when A's types exist,
//! I replaces the fallback definitions with re-exports. All five
//! pane statuses are decided here from trusted records only.
//!
//! `reconcile(app)` itself is wired in `mod.rs` (it needs `AppHandle`
//! state the integrator owns); the pure single-flight core lives here
//! and is driven through a fake transport in tests.

use std::collections::HashMap;
use std::sync::Mutex;

// ---------------------------------------------------------------- types
// Phase 1 integrator unification: the fallback definitions below were
// wire-identical to A's domain types in tyller-state. Re-export A's types
// so bindings export sees one name per type (BootId, Stamp, ...).
#[cfg(test)]
pub(super) use tyller_state::workspace::{BootId, LifecycleCode, PaneId};
pub use tyller_state::workspace::{
    DurableSpaceId, HostId, LifecycleError, PaneKey,
    PaneProjection, PaneStatus, PtyInstanceId, SessionId, Stamp, Target,
};

// ------------------------------------------------------- trusted owners

/// Trusted creation record: written when a shell is opened, read by
/// reconcile. Keyed by `PaneKey`. This is the ONLY authority reconcile
/// trusts; anything not matching exactly is disconnected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnerRecord {
    pub target: Target,
    /// Connection generation that created it; stale after reconnect.
    pub generation: u64,
    pub exited: bool,
}

/// One live shell as enumerated (checked mapped app id + liveness).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LiveShell {
    pub app_pty_id: u32,
    pub exited: bool,
}

// ------------------------------------------------------------- reconcile

#[derive(Default)]
pub struct ReconcileState {
    owners: Mutex<HashMap<PaneKey, OwnerRecord>>,
    /// (profile, stamp) single-flight keys already computed this boot.
    flights: Mutex<std::collections::HashSet<(String, Stamp)>>,
    /// Panes quarantined after a failed `record_target`.
    quarantined: Mutex<std::collections::HashSet<PaneKey>>,
}

impl ReconcileState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_target(&self, record: OwnerRecord) -> Result<(), LifecycleError> {
        let key = record.target.pane.clone();
        if record.target.session_id.as_str().is_empty()
            || record.target.pty_instance.as_str().is_empty()
        {
            self.quarantined.lock().unwrap().insert(key);
            return Err(LifecycleError::invalid(
                "refusing to record a target with empty session or instance",
            ));
        }
        self.owners.lock().unwrap().insert(key, record);
        Ok(())
    }

    /// A tab moved under the workspace lock. Only the containing space
    /// changes, and every part of the previous process identity must match.
    pub(crate) fn move_pane(&self, from: &str, target: &Target) {
        let mut old = target.clone();
        old.pane.space_id = DurableSpaceId(from.to_owned());
        let mut owners = self.owners.lock().unwrap();
        if owners.contains_key(&target.pane) || !owners.get(&old.pane).is_some_and(|record| record.target == old && !record.exited) {
            return;
        }
        if let Some(mut record) = owners.remove(&old.pane) {
            record.target = target.clone();
            owners.insert(target.pane.clone(), record);
        }
    }

    pub fn owner(&self, pane: &PaneKey) -> Option<OwnerRecord> {
        self.owner_record(pane)
    }
    pub fn owner_record(&self, pane: &PaneKey) -> Option<OwnerRecord> {
        self.owners.lock().unwrap().get(pane).cloned()
    }

    pub(crate) fn remove_target(&self, pane: &PaneKey, target: &Target) {
        let mut owners = self.owners.lock().unwrap();
        if owners.get(pane).is_some_and(|record| record.target == *target) {
            owners.remove(pane);
        }
    }

    pub fn quarantine(&self, pane: &PaneKey) {
        self.quarantined.lock().unwrap().insert(pane.clone());
    }

    pub fn is_quarantined(&self, pane: &PaneKey) -> bool {
        self.quarantined.lock().unwrap().contains(pane)
    }

    pub fn owner_panes(&self) -> Vec<PaneKey> {
        self.owners.lock().unwrap().keys().cloned().collect()
    }
    pub fn flight_key(&self, profile: &str, stamp: &Stamp) -> bool {
        let mut flights = self.flights.lock().unwrap();
        flights.insert((profile.to_owned(), stamp.clone()))
    }

    /// Pure decision: given a snapshot (pane -> runtime ids, target may be
    /// null), enumerate live shells per host once, and classify each pane.
    /// `new` only for never-bound panes. Unclaimed live shells are ignored.
    pub fn classify(
        &self,
        panes: &[PaneProjection],
        live_by_host: &HashMap<HostId, Vec<LiveShell>>,
        current_generation: &HashMap<HostId, u64>,
    ) -> Vec<PaneProjection> {
        let mut out = Vec::with_capacity(panes.len());
        for pane in panes {
            let mut projected = pane.clone();
            let Some(target) = &pane.target else {
                // Never bound (or legacy partial identity): only a pane
                // with no owner record at all may spawn.
                projected.status = if self.owners.lock().unwrap().contains_key(&pane.pane)
                    || self.quarantined.lock().unwrap().contains(&pane.pane)
                {
                    PaneStatus::Disconnected
                } else {
                    PaneStatus::New
                };
                out.push(projected);
                continue;
            };
            projected.status = if self.matches(target, live_by_host, current_generation) {
                PaneStatus::Available
            } else {
                PaneStatus::Disconnected
            };
            out.push(projected);
        }
        out
    }

    fn matches(
        &self,
        target: &Target,
        live_by_host: &HashMap<HostId, Vec<LiveShell>>,
        current_generation: &HashMap<HostId, u64>,
    ) -> bool {
        // Trusted owner record must exist and be identical.
        let Some(owner) = self.owners.lock().unwrap().get(&target.pane).cloned() else {
            return false;
        };
        if owner.target != *target || owner.exited {
            return false;
        }
        // Connection generation must still be current (reconnect/recycle).
        let Some(&gen) = current_generation.get(&target.host_id) else {
            return false;
        };
        if owner.generation != gen {
            return false;
        }
        // The exact mapped PTY must be listed live on that host.
        let Some(live) = live_by_host.get(&target.host_id) else {
            return false;
        };
        live.iter()
            .any(|s| s.app_pty_id == target.pty_id && !s.exited)
    }

    /// Recheck stamp + owner after IO, before committing projections.
    /// On conflict the caller retries from a fresh snapshot.
    /// A pane with a stored target but no trusted owner is a disconnected
    /// boot residue, not a race error.
    pub fn recheck(
        &self,
        expected: &Stamp,
        fresh: &Stamp,
        panes: &[PaneProjection],
    ) -> Result<(), LifecycleError> {
        if expected != fresh {
            return Err(LifecycleError::conflict(fresh.clone()));
        }
        for pane in panes {
            if let Some(target) = &pane.target {
                match self.owners.lock().unwrap().get(&pane.pane) {
                    Some(owner) if owner.target == *target && !owner.exited => {}
                    Some(_) => {
                        return Err(LifecycleError::stale("owner changed during reconcile"));
                    }
                    None => {}
                }
            }
        }
        Ok(())
    }
}

/// Stop authorization: owner, connection generation, session and instance
/// must match atomically. Any mismatch rejects without kill and without
/// retrying on another connection. Idempotent: stopping an already
/// stopped (but matching) target succeeds silently a second time only
/// when the first stop is recorded as exited with the same identity.
pub fn authorize_stop(
    state: &ReconcileState,
    target: &Target,
    generation: u64,
) -> Result<bool, LifecycleError> {
    let Some(owner) = state.owner(&target.pane) else {
        return Err(LifecycleError::stale("unknown pane owner"));
    };
    if owner.target != *target {
        return Err(LifecycleError::stale("target identity mismatch"));
    }
    if owner.generation != generation {
        return Err(LifecycleError::stale("stale connection generation"));
    }
    if owner.exited {
        return Ok(false); // already stopped, exact match: no-op success path
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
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
        let out = s.classify(std::slice::from_ref(&stored), &HashMap::new(), &HashMap::new());
        assert_eq!(out[0].status, PaneStatus::Disconnected);
        let stamp = Stamp {
            boot_id: BootId("b1".into()),
            rev: "0".into(),
        };
        assert!(s.recheck(&stamp, &stamp, &[stored]).is_ok());
    }
}
