//! Solid access seam owned by the integrator (I) in `remote_access.rs`.
//!
//! This module only defines the shapes `web_remote` consumes. Until I
//! attaches a provider with `WebRemoteState::attach_access`, every check
//! fails closed: no snapshot is served and no PTY is authorized. A monitor
//! document nonce never grants access alone; it only correlates a document
//! with the authenticated device and grant epoch that first used it.

use std::collections::{BTreeSet, HashMap};
use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};

use tokio::sync::watch;

use super::tabs::TabSnapshot;

/// Mirrors I's `AccessScope` (authenticated state only, never headers).
#[derive(Clone, Debug)]
pub struct AccessScope {
    pub device_id: String,
    pub tab: String,
    pub session_id: String,
    pub document_id: String,
    pub grant_epoch: u64,
    pub space_ids: BTreeSet<String>,
}

#[derive(Clone, Debug)]
pub struct AccessError {
    pub code: String,
    pub message: String,
}

impl AccessError {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn denied(message: &str) -> Self {
        Self::new("forbidden", message)
    }

    pub fn unassigned() -> Self {
        Self::new("unassigned", "No spaces assigned")
    }

    pub fn grant_changed() -> Self {
        Self::new("grant_changed", "This device's grant changed")
    }

    pub fn unauthenticated() -> Self {
        Self::new("unauthenticated", "Pair this device first.")
    }

    pub fn not_found(message: &str) -> Self {
        Self::new("not_found", message)
    }

    /// The tab a command named is in no Space: there is nothing left to do.
    pub fn tab_gone() -> Self {
        Self::new("tab_gone", "That tab is already closed.")
    }

    pub fn invalid_request(message: &str) -> Self {
        Self::new("invalid_request", message)
    }

    pub fn stale_revision(message: &str) -> Self {
        Self::new("stale_revision", message)
    }

    pub fn confirmation_required(message: &str) -> Self {
        Self::new("confirmation_required", message)
    }

    pub fn workspace_unavailable(message: &str) -> Self {
        Self::new("workspace_unavailable", message)
    }

    pub fn stream_expired(message: &str) -> Self {
        Self::new("stream_expired", message)
    }
}

/// Provider I implements in `remote_access.rs` on an app-managed service.
pub trait AccessProvider: Send + Sync {
    fn current(&self, scope: &AccessScope) -> bool;
    /// Why this scope gets no session: `workspace_unavailable` while the host
    /// has not loaded its Spaces yet, `unassigned` when none of them is granted.
    fn refusal(&self, scope: &AccessScope) -> Option<AccessError> {
        (!self.current(scope)).then(AccessError::unassigned)
    }
    /// The running host's id; tab ids mean nothing under another one.
    fn boot_id(&self) -> Option<String> {
        None
    }
    fn snapshot(&self, scope: &AccessScope) -> Result<TabSnapshot, AccessError>;
    fn image_target(
        &self,
        _scope: &AccessScope,
        _id: u32,
    ) -> Option<(crate::modules::workspace::WorkspaceEnv, String)> {
        None
    }
    fn authorize_pty(&self, scope: &AccessScope, pty_id: u32) -> Result<(), AccessError>;
    /// Tab mutation route-through: I performs the action after scope and
    /// stamp comparison. `Ok(Some(tab_id))` for `new`, `Ok(None)` for close.
    /// `confirmed` applies to close: a dirty/busy tab requires confirmation.
    #[allow(clippy::too_many_arguments)]
    fn tab_action(
        &self,
        scope: &AccessScope,
        action: &str,
        space_id: Option<&str>,
        tab_id: Option<u32>,
        mode: &str,
        expected_version: u64,
        confirmed: bool,
    ) -> Result<Option<u32>, AccessError> {
        let _ = (
            scope,
            action,
            space_id,
            tab_id,
            mode,
            expected_version,
            confirmed,
        );
        Err(AccessError::denied("access provider not wired"))
    }
    /// A terminal tab running one of the host's installed shells (the
    /// Terminal submenu), only a shell `pty_list_shells` reports.
    fn open_shell_tab(
        &self,
        scope: &AccessScope,
        space_id: &str,
        shell: &str,
        expected_version: u64,
    ) -> Result<u32, AccessError> {
        let _ = (scope, space_id, shell, expected_version);
        Err(AccessError::denied("access provider not wired"))
    }
    /// Opens an agent group in a granted space and types `command` into each
    /// of its shells, as the desktop's Agents launcher does.
    #[allow(clippy::too_many_arguments)]
    fn launch_agents(
        &self,
        scope: &AccessScope,
        space_id: &str,
        title: &str,
        instances: u8,
        command: &str,
        expected_version: u64,
    ) -> Result<u32, AccessError> {
        let _ = (scope, space_id, title, instances, command, expected_version);
        Err(AccessError::denied("access provider not wired"))
    }
    /// Scoped Solid app commands (state stream, workspace command, explorer).
    fn app_invoke<'a>(
        &'a self,
        scope: AccessScope,
        cmd: String,
        args: serde_json::Value,
    ) -> Pin<Box<dyn Future<Output = Result<serde_json::Value, AccessError>> + Send + 'a>> {
        let _ = (scope, cmd, args);
        Box::pin(async { Err(AccessError::denied("scoped app commands are not wired")) })
    }
    /// Wake-up source for snapshot/access invalidation.
    fn subscribe_changes(&self) -> watch::Receiver<u64> {
        static NEVER: OnceLock<watch::Sender<u64>> = OnceLock::new();
        NEVER
            .get_or_init(|| {
                let (tx, _rx) = watch::channel(0u64);
                tx
            })
            .subscribe()
    }
    /// Granted local space roots (display, canonical) for a remote document
    /// token, or empty when the token is unknown / not remote.
    fn granted_space_roots_for_token(&self, _token: &str) -> Vec<(String, PathBuf)> {
        Vec::new()
    }

    /// Canonical roots of spaces granted to this scope. Used by the relay to
    /// confine browser-originated commands that carry paths (e.g. lsp_spawn,
    /// fs_download_grant) to the device's granted spaces.
    fn granted_space_roots(&self, _scope: &AccessScope) -> Vec<PathBuf> {
        Vec::new()
    }

    /// SSH space roots (host, root path) granted to this scope.
    fn granted_ssh_space_roots(&self, _scope: &AccessScope) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Every existing Space the host has, for a headless host's first full
    /// pairing. Empty until implemented (fail-closed).
    fn all_space_ids(&self) -> BTreeSet<String> {
        BTreeSet::new()
    }
}

/// Fail-closed provider used until I attaches the real one.
pub struct DenyAllAccess;
impl AccessProvider for DenyAllAccess {
    fn current(&self, _s: &AccessScope) -> bool {
        false
    }
    fn snapshot(&self, _s: &AccessScope) -> Result<TabSnapshot, AccessError> {
        Err(AccessError::denied("remote access scope is not wired"))
    }
    fn authorize_pty(&self, _s: &AccessScope, _p: u32) -> Result<(), AccessError> {
        Err(AccessError::denied("remote access scope is not wired"))
    }
}

/// Fresh 128-bit monitor document nonce, hex encoded (32 chars).
pub fn mint_document_nonce() -> String {
    let mut b = [0u8; 16];
    if getrandom::fill(&mut b).is_err() {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        b[..16].copy_from_slice(&t.to_le_bytes()[..16]);
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn valid_document_nonce(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|c| c.is_ascii_hexdigit())
}

#[derive(Clone)]
struct DocBind {
    device_id: String,
    grant_epoch: u64,
    session_id: Option<String>,
    delivered_version: u64,
    generation: u64,
    open: usize,
}

/// Binds document nonces to (device, grant_epoch, optional session) on first
/// use and tracks the last delivered snapshot version per document. Expires
/// when the final stream disconnects (generation-guarded) or on epoch/revoke.
#[derive(Default)]
pub struct DocumentRegistry {
    inner: Mutex<InnerDocs>,
}

#[derive(Default)]
struct InnerDocs {
    docs: HashMap<String, DocBind>,
    next_generation: u64,
}

impl DocumentRegistry {
    #[cfg(test)]
    pub fn bind(&self, doc: &str, device: &str, epoch: u64) -> bool {
        self.bind_for(doc, device, epoch, None)
    }

    pub fn bind_for(&self, doc: &str, device: &str, epoch: u64, session: Option<&str>) -> bool {
        if !valid_document_nonce(doc) {
            return false;
        }
        let mut g = self.inner.lock().unwrap();
        match g.docs.get_mut(doc) {
            Some(b) => {
                if b.device_id != device || b.grant_epoch != epoch {
                    return false;
                }
                // Exact binding: never upgrade monitor<->app. A bound app
                // session requires that exact session; a bound monitor
                // (session_id None) forbids presenting one.
                match (&b.session_id, session) {
                    (Some(existing), Some(s)) if existing == s => {}
                    (None, None) => {}
                    _ => return false,
                }
                true
            }
            None => {
                g.next_generation = g.next_generation.wrapping_add(1).max(1);
                let generation = g.next_generation;
                g.docs.insert(
                    doc.into(),
                    DocBind {
                        device_id: device.into(),
                        grant_epoch: epoch,
                        session_id: session.map(str::to_string),
                        delivered_version: 0,
                        generation,
                        open: 0,
                    },
                );
                true
            }
        }
    }

    /// Exact live binding check: device, epoch, and session when supplied.
    pub fn valid(&self, doc: &str, device: &str, epoch: u64, session: Option<&str>) -> bool {
        let g = self.inner.lock().unwrap();
        let Some(b) = g.docs.get(doc) else {
            return false;
        };
        if b.device_id != device || b.grant_epoch != epoch {
            return false;
        }
        // Exact: bound app session requires that session; bound monitor
        // (None) requires no session presented. None never wildcards.
        match (&b.session_id, session) {
            (Some(existing), Some(s)) => existing == s,
            (None, None) => true,
            _ => false,
        }
    }

    /// Registers an opened stream; returns the binding generation for the
    /// matching close call. None when the binding disappeared.
    pub fn open(&self, doc: &str) -> Option<u64> {
        let mut g = self.inner.lock().unwrap();
        let b = g.docs.get_mut(doc)?;
        b.open += 1;
        Some(b.generation)
    }

    /// Releases one stream. The final disconnect expires the binding unless
    /// generation moved on in the meantime.
    pub fn close(&self, doc: &str, generation: u64) {
        let mut g = self.inner.lock().unwrap();
        let remove = match g.docs.get_mut(doc) {
            Some(b) if b.generation == generation => {
                b.open = b.open.saturating_sub(1);
                b.open == 0
            }
            _ => false,
        };
        if remove {
            g.docs.remove(doc);
        }
    }

    pub fn note_delivered(&self, doc: &str, version: u64) {
        if let Some(b) = self.inner.lock().unwrap().docs.get_mut(doc) {
            b.delivered_version = version;
        }
    }
    pub fn delivered(&self, doc: &str) -> Option<u64> {
        self.inner
            .lock()
            .unwrap()
            .docs
            .get(doc)
            .map(|b| b.delivered_version)
    }
    #[cfg(test)]
    pub fn expire(&self, doc: &str) {
        self.inner.lock().unwrap().docs.remove(doc);
    }
    pub fn invalidate_device(&self, device: &str) {
        self.inner
            .lock()
            .unwrap()
            .docs
            .retain(|_, b| b.device_id != device);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nonce_shape_and_binding() {
        let n = mint_document_nonce();
        assert!(valid_document_nonce(&n));
        assert!(!valid_document_nonce("x"));
        let r = DocumentRegistry::default();
        assert!(r.bind(&n, "dev1", 1));
        assert!(r.bind(&n, "dev1", 1));
        assert!(!r.bind(&n, "dev2", 1));
        assert!(!r.bind(&n, "dev1", 2));
        r.note_delivered(&n, 7);
        assert_eq!(r.delivered(&n), Some(7));
        r.expire(&n);
        assert_eq!(r.delivered(&n), None);
        // Session-bound exact checks, epoch zero and generation-guarded close.
        assert!(r.bind_for(&n, "dev1", 0, Some("sess-a")));
        assert!(r.valid(&n, "dev1", 0, Some("sess-a")));
        assert!(!r.valid(&n, "dev1", 0, Some("sess-b")));
        assert!(
            !r.bind(&n, "dev1", 0),
            "app-bound doc must not be read as monitor"
        );
        assert!(
            !r.valid(&n, "dev1", 0, None),
            "omitted session must not wildcard an app-bound doc"
        );
        assert!(r.valid(&n, "dev1", 0, Some("sess-a")));
        assert!(!r.bind_for(&n, "dev1", 0, Some("sess-b")));
        let gen = r.open(&n).unwrap();
        r.close(&n, gen);
        assert_eq!(r.delivered(&n), None, "final disconnect expires the nonce");
        assert!(!r.valid(&n, "dev1", 0, None));
    }
    #[test]
    fn deny_all_is_fail_closed() {
        let s = AccessScope {
            device_id: "d".into(),
            tab: String::new(),
            session_id: String::new(),
            document_id: "x".into(),
            grant_epoch: 0,
            space_ids: BTreeSet::new(),
        };
        assert!(!DenyAllAccess.current(&s));
        assert!(DenyAllAccess.snapshot(&s).is_err());
        assert!(DenyAllAccess.authorize_pty(&s, 1).is_err());
    }
}
