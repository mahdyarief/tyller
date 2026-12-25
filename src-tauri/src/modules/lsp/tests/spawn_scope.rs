use super::*;

use tyller_workspace_core::env::SshHost;

fn ssh_env() -> WorkspaceEnv {
    WorkspaceEnv::Ssh {
        host: SshHost::try_from("dev@example.invalid".to_string()).unwrap(),
    }
}

#[test]
fn ssh_workspace_never_spawns_a_local_language_server() {
    let reason = spawn_rejection(&ssh_env()).expect("SSH must be rejected");
    assert!(reason.contains("SSH"), "{reason}");
}

#[test]
fn wsl_workspace_is_explicitly_unsupported() {
    let reason = spawn_rejection(&WorkspaceEnv::Wsl {
        distro: "Ubuntu".into(),
    })
    .expect("WSL must be rejected");
    assert!(reason.contains("WSL"), "{reason}");
}

#[test]
fn local_workspace_may_spawn() {
    assert_eq!(spawn_rejection(&WorkspaceEnv::Local), None);
    assert_eq!(spawn_rejection(&WorkspaceEnv::default()), None);
}
