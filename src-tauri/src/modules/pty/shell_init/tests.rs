use tyller_workspace_core::env::SshHost;

use super::build_command;
use crate::modules::workspace::WorkspaceEnv;

#[test]
fn an_ssh_workspace_never_gets_a_local_shell() {
    let workspace = WorkspaceEnv::Ssh {
        host: SshHost::try_from("box".to_string()).unwrap(),
    };
    let refused = build_command(None, workspace, false, None, None).err();
    assert_eq!(
        refused.as_deref(),
        Some("SSH workspace cannot spawn a local shell")
    );
}
