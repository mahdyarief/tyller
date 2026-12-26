//! App-level `reconcile(app)`.
//!
//! Uses `WorkspaceService::pane_snapshot` for the actual stamp and panes.
//! Enumerates live in-process sessions only; unverified targets are
//! `Disconnected`. Single-flight is serialized, then rechecked after IO.

use std::collections::HashMap;

use tauri::Manager;

use super::reconcile::{HostId, LifecycleError, PaneProjection};
use super::PtyState;

pub const LOCAL_HOST: &str = "local";

pub(crate) async fn reconcile(
    app: &tauri::AppHandle,
) -> Result<Vec<PaneProjection>, LifecycleError> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap();
    let state = app.state::<PtyState>();
    let (stamp, snapshot_panes) = app
        .state::<crate::modules::workspace_state::WorkspaceService>()
        .pane_snapshot()?;
    if !state.reconcile_flight(&stamp) {
        return Ok(state.current_projections());
    }
    let live: Vec<(u32, Option<u32>)> = state
        .sessions_snapshot()
        .into_iter()
        .filter(|(_, _, f)| !f)
        .map(|(id, leaf, _)| (id, leaf))
        .collect();
    let mut live_by_host: HashMap<HostId, Vec<super::reconcile::LiveShell>> = HashMap::new();
    live_by_host.insert(
        HostId(LOCAL_HOST.into()),
        live.iter()
            .map(|(id, _)| super::reconcile::LiveShell {
                app_pty_id: *id,
                exited: false,
            })
            .collect(),
    );
    let mut gens: HashMap<HostId, u64> = HashMap::new();
    gens.insert(HostId(LOCAL_HOST.into()), 0);
    for (host, gen) in state.host_generations() {
        gens.insert(HostId(host), gen);
    }
    // Verified hosted inventory: reattach ONLY when `reattach_verified`
    // confirms host + instance + pane identity. Unverified targets stay
    // Disconnected — classify never spawns, so zero replacement shells.
    for (endpoint, listing) in state.hosted_endpoints() {
        let host = HostId(endpoint.profile.clone());
        gens.entry(host.clone()).or_insert(endpoint.generation);
        for pane in &snapshot_panes {
            let Some(target) = &pane.target else { continue };
            if target.host_id != host {
                continue;
            }
            let claimed_pane =
                super::hosted_ids::wire_id(target.pty_id).unwrap_or(u64::from(target.pty_id));
            let claimed_pane = u32::try_from(claimed_pane).unwrap_or(u32::MAX);
            if let Some(wire) = super::hosted::reattach_verified(
                &endpoint,
                target.pty_instance.as_str(),
                claimed_pane,
                &listing,
            ) {
                if let Ok(app_pty_id) = super::hosted_ids::app_id(wire) {
                    live_by_host.entry(host.clone()).or_default().push(
                        super::reconcile::LiveShell {
                            app_pty_id,
                            exited: false,
                        },
                    );
                }
            }
        }
    }
    let projected = state.reconcile_classify(&snapshot_panes, &live_by_host, &gens);
    let (stamp2, _) = app
        .state::<crate::modules::workspace_state::WorkspaceService>()
        .pane_snapshot()?;
    state.recheck(&stamp, &stamp2, &projected)?;
    Ok(projected)
}

#[cfg(test)]
mod tests {
    use super::super::reconcile::{
        DurableSpaceId, OwnerRecord, PaneId, PaneKey, PaneStatus, ReconcileState, Target,
    };
    use super::*;

    #[test]
    fn unverified_hosted_pane_stays_disconnected_and_spawns_nothing() {
        let endpoint = super::super::hosted::VerifiedEndpoint {
            profile: "host-a".into(),
            socket_path: "/s".into(),
            instance: "inst-1".into(),
            generation: 3,
        };
        let listing = vec![super::super::hosted::PtyInfo {
            id: 7,
            started_ms: 1,
            exit: None,
        }];
        let pane = PaneKey {
            space_id: DurableSpaceId("sp1".into()),
            pane_id: PaneId("p1".into()),
        };
        let target = Target {
            pane: pane.clone(),
            host_id: HostId("host-a".into()),
            session_id: super::super::reconcile::SessionId("sess-7".into()),
            pty_instance: super::super::reconcile::PtyInstanceId("wrong-instance".into()),
            pty_id: 7,
        };
        let state = ReconcileState::new();
        state
            .record_target(OwnerRecord {
                target: target.clone(),
                generation: 3,
                exited: false,
            })
            .unwrap();
        let projection = PaneProjection {
            pane: pane.clone(),
            tab_id: 1,
            leaf_id: 2,
            target: Some(target),
            status: PaneStatus::Disconnected,
        };
        // Same path as reconcile(): only a verified reattach enters live_by_host.
        let mut live_by_host: HashMap<HostId, Vec<super::super::reconcile::LiveShell>> =
            HashMap::new();
        if let Some(wire) = super::super::hosted::reattach_verified(
            &endpoint,
            projection.target.as_ref().unwrap().pty_instance.as_str(),
            7,
            &listing,
        ) {
            live_by_host
                .entry(HostId("host-a".into()))
                .or_default()
                .push(super::super::reconcile::LiveShell {
                    app_pty_id: wire as u32,
                    exited: false,
                });
        }
        let gens = HashMap::from([(HostId("host-a".into()), 3u64)]);
        let out = state.classify(&[projection], &live_by_host, &gens);
        assert_eq!(out[0].status, PaneStatus::Disconnected);
        assert!(
            live_by_host.is_empty(),
            "mismatch adds no live shell, spawns zero"
        );
    }
}
