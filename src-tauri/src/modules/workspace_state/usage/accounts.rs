//! Signing in to an extra account: a normal terminal with its folder set. The
//! person starts the login there; Tyller types nothing and reads nothing.

use super::super::worker_tabs;
use super::*;
use crate::modules::agent_adapters::Launch;
use crate::modules::pty::{worker, PtyState};
use crate::modules::workspace::WorkspaceRegistry;
use tyller_state::workspace::TabId;

/// The accounts lie beside the workspace file.
pub(super) fn data_dir(workspace: &Path) -> &Path {
    workspace.parent().unwrap_or(Path::new(""))
}

/// The person's own shell, after one line that tells whose terminal this is.
/// The tab has no such name: after a restart of the app it comes back as a
/// plain terminal, where a login would replace the CLI's own.
fn shell(login: &profiles::Login) -> Launch {
    let shell = std::env::var("SHELL").ok();
    let shell = shell.filter(|shell| Path::new(shell).is_absolute());
    let told = format!(
        "This terminal is for the account \"{}\". To sign in, run: {}",
        login.profile.label,
        login.command()
    );
    let script = r#"printf '%s\n\n' "$1"; exec "$2""#;
    Launch {
        command: String::new(),
        argv: vec![
            "/bin/sh".into(),
            "-c".into(),
            script.into(),
            "sh".into(),
            told,
            shell.unwrap_or_else(|| "/bin/sh".into()),
        ],
        env: Vec::new(),
        manual: true,
        auto: false,
    }
}

pub(super) fn open_sign_in(
    app: &AppHandle,
    caller: &Caller,
    space_id: &str,
    account: &str,
) -> Result<TabId, String> {
    let service = app.state::<WorkspaceService>();
    let ptys = app.state::<PtyState>();
    let registry = app.state::<WorkspaceRegistry>();
    service.with_session(|session| {
        let (meta, root) = local_root(&session.model, space_id)?;
        authorize(app, caller, meta, Action::Account)?;
        let meta = meta.clone();
        let login = profiles::login(data_dir(&session.path), account)?;
        let opened = worker_tabs::admit_shell(
            session,
            &app.state(),
            space_id,
            worker_tabs::ContinueDeps {
                check_grant: &|| authorize(app, caller, &meta, Action::Account).map(|_| ()),
                authorized: &|path| registry.is_authorized(path),
                spawn: &|window, tab, leaf| {
                    let root = Path::new(&root);
                    worker::spawn_worker(
                        app,
                        window,
                        tab,
                        leaf,
                        root,
                        &shell(&login),
                        Some(&login),
                        None,
                    )
                    .map(|(pty, _)| pty)
                },
                record_target: &|target| ptys.record_workspace_target(target.clone()),
                rollback: &|pty, target| worker::rollback(&ptys, pty, target),
            },
        )?;
        service.changed(session);
        Ok(opened.0)
    })
}

#[cfg(all(test, unix))]
#[test]
fn the_sign_in_terminal_tells_its_account_and_runs_nothing_of_the_name() {
    let temp = tempfile::tempdir().unwrap();
    let label = "$(touch made) `touch made`".to_owned();
    let provider = "codex".to_owned();
    profiles::change(temp.path(), &Change::Add { provider, label }).unwrap();
    let list = std::fs::read(temp.path().join("agent-accounts.json")).unwrap();
    let list: Value = serde_json::from_slice(&list).unwrap();
    let reference = list["accounts"][0]["reference"].as_str().unwrap();
    let login = profiles::login_in(temp.path(), temp.path(), reference).unwrap();
    let mut argv = shell(&login).argv;
    *argv.last_mut().unwrap() = "/bin/true".into();
    let out = std::process::Command::new(&argv[0])
        .args(&argv[1..])
        .current_dir(temp.path())
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("\"$(touch made) `touch made`\""), "{text}");
    assert!(text.contains("run: codex login"), "{text}");
    assert!(!temp.path().join("made").exists());
}
