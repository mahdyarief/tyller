use super::*;

impl PtyState {
    // -- reconcile_app adapters (owned file, exclusive paths) ----------
    pub(crate) fn session_handle(&self, id: u32) -> Option<Arc<session::Session>> {
        self.sessions
            .read()
            .unwrap()
            .get(&id)
            .cloned()
            .filter(|s| !s.is_finished())
    }
    pub(crate) fn pty_ids(&self) -> Vec<u32> {
        self.sessions.read().unwrap().keys().copied().collect()
    }
    pub(crate) fn reconcile_flight(&self, stamp: &reconcile::Stamp) -> bool {
        self.reconcile.flight_key("local", stamp)
    }
    pub(crate) fn sessions_snapshot(&self) -> Vec<(u32, Option<u32>, bool)> {
        self.sessions
            .read()
            .unwrap()
            .iter()
            .map(|(id, s)| {
                (
                    *id,
                    s.pane_id,
                    s.finished.load(std::sync::atomic::Ordering::Acquire),
                )
            })
            .collect()
    }
    pub(crate) fn host_generations(&self) -> Vec<(String, u64)> {
        // Hosted generations are tracked per endpoint in reconcile registry;
        // local-only builds report none. Verified hosted inventory is queried
        // in reconcile_app via HostedClient::inventory when an endpoint is configured.
        Vec::new()
    }
    /// Register a verified hosted endpoint + listing for reconcile.
    /// `reconcile_app` reattaches ONLY via `hosted::reattach_verified`.
    pub(crate) fn set_hosted_endpoints(
        &self,
        endpoints: Vec<(hosted::VerifiedEndpoint, Vec<hosted::PtyInfo>)>,
    ) {
        *self.hosted_endpoints.write().unwrap() = endpoints;
    }
    pub(crate) fn hosted_endpoints(&self) -> Vec<(hosted::VerifiedEndpoint, Vec<hosted::PtyInfo>)> {
        self.hosted_endpoints.read().unwrap().clone()
    }
    /// Discover a hosted endpoint from operator config
    /// (`TYLLER_HOSTED_SOCKET`, optional `TYLLER_HOSTED_PROFILE` /
    /// `TYLLER_HOSTED_GENERATION`), verify its instance against the
    /// sibling `control.json`, and register its listing so
    /// `reconcile_app` can call `hosted::reattach_verified`. Fail-closed:
    /// no config or any verification error leaves the list empty.
    pub(crate) fn discover_hosted_endpoints(&self) {
        let Ok(socket) = std::env::var("TYLLER_HOSTED_SOCKET") else {
            return;
        };
        if socket.trim().is_empty() {
            return;
        }
        let profile =
            std::env::var("TYLLER_HOSTED_PROFILE").unwrap_or_else(|_| "hosted".to_string());
        let generation: u64 = std::env::var("TYLLER_HOSTED_GENERATION")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|g| *g > 0)
            .unwrap_or(1);
        let instance = match hosted::control_instance_at(std::path::Path::new(&socket)) {
            Ok(instance) => instance,
            Err(e) => {
                log::warn!("hosted endpoint discovery failed closed: {e}");
                return;
            }
        };
        let endpoint = hosted::VerifiedEndpoint {
            profile,
            socket_path: socket,
            instance,
            generation,
        };
        match hosted::HostedTransport::connect(endpoint.clone()) {
            Ok(transport) => match transport.list() {
                Ok(wire) => {
                    let listing: Vec<hosted::PtyInfo> =
                        wire.iter().map(hosted::PtyInfo::from_wire).collect();
                    self.set_hosted_endpoints(vec![(endpoint, listing)]);
                }
                Err(e) => log::warn!("hosted endpoint listing failed closed: {e}"),
            },
            Err(e) => log::warn!("hosted endpoint connect failed closed: {e}"),
        }
    }
    pub(crate) fn move_pane(&self, from: &str, target: &reconcile::Target) {
        self.reconcile.move_pane(from, target);
    }

    pub(crate) fn owner_panes(&self) -> Vec<reconcile::PaneKey> {
        self.reconcile.owner_panes()
    }
    pub(crate) fn owner_target(&self, pane: &reconcile::PaneKey) -> Option<reconcile::Target> {
        self.reconcile.owner(pane).map(|o| o.target)
    }
    pub(crate) fn reconcile_classify(
        &self,
        panes: &[reconcile::PaneProjection],
        live: &std::collections::HashMap<reconcile::HostId, Vec<reconcile::LiveShell>>,
        gens: &std::collections::HashMap<reconcile::HostId, u64>,
    ) -> Vec<reconcile::PaneProjection> {
        self.reconcile.classify(panes, live, gens)
    }
    pub(crate) fn recheck(
        &self,
        a: &reconcile::Stamp,
        b: &reconcile::Stamp,
        panes: &[reconcile::PaneProjection],
    ) -> Result<(), reconcile::LifecycleError> {
        self.reconcile.recheck(a, b, panes)
    }
    pub(crate) fn current_projections(&self) -> Vec<reconcile::PaneProjection> {
        // Filtered to live sessions only; exited owners are disconnected.
        self.reconcile
            .owner_panes()
            .into_iter()
            .map(|pane| {
                let live = self.reconcile.owner(&pane).is_some_and(|o| {
                    !o.exited && self.sessions.read().unwrap().contains_key(&o.target.pty_id)
                });
                let target = self.reconcile.owner(&pane).map(|o| o.target);
                reconcile::PaneProjection {
                    pane,
                    tab_id: 0,
                    leaf_id: 0,
                    target,
                    status: if live {
                        reconcile::PaneStatus::Available
                    } else {
                        reconcile::PaneStatus::Disconnected
                    },
                }
            })
            .collect()
    }
}

impl PtyState {
    /// Snapshot the live process identity and last OSC 7 path without keeping
    /// the sessions map locked during OS process inspection.
    pub(crate) fn live_shell_paths(&self) -> Vec<(u32, Option<String>)> {
        self.sessions
            .read()
            .unwrap()
            .values()
            .filter(|s| !s.exited.load(std::sync::atomic::Ordering::Acquire))
            .map(|s| (s.shell_pid, s.cwd.lock().unwrap().clone()))
            .collect()
    }
}
