//! Starting a past conversation in a new tab.

use super::*;

/// `granted_root` is the root the caller was allowed to use; without one the
/// folder is outside every Space and the tab is private.
pub(crate) struct ContinuedTerminal<'a> {
    pub space_id: &'a str,
    pub cwd: &'a Path,
    pub granted_root: Option<&'a Path>,
    pub identity: &'a tyller_state::workspace::AgentSessionRef,
}

impl WorkspaceService {
    /// Starts a past conversation in a new tab, or leaves no trace of it.
    pub(crate) fn open_continued_terminal(
        &self,
        app: &AppHandle,
        request: ContinuedTerminal<'_>,
        check_grant: impl Fn() -> Result<(), String>,
    ) -> Result<(TabId, u32), String> {
        let ptys = app.state::<PtyState>();
        let registry = app.state::<workspace::WorkspaceRegistry>();
        self.with_session(|session| {
            let opened = worker_tabs::admit_continued(
                session,
                &app.state::<StateStream>(),
                &request,
                worker_tabs::ContinueDeps {
                    check_grant: &check_grant,
                    authorized: &|path| registry.is_authorized(path),
                    spawn: &|window, tab, leaf| {
                        super::super::pty::worker::spawn_continued(
                            app,
                            window,
                            tab,
                            leaf,
                            request.cwd,
                            request.identity,
                        )
                    },
                    record_target: &|target| ptys.record_workspace_target(target.clone()),
                    rollback: &|pty, target| {
                        super::super::pty::worker::rollback(&ptys, pty, target)
                    },
                },
            )?;
            self.changed(session);
            Ok(opened)
        })
    }
}
