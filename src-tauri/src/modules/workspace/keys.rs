use super::WorkspaceEnv;

pub(in crate::modules) fn workspace_key(workspace: &WorkspaceEnv) -> String {
    match workspace {
        WorkspaceEnv::Local => "local".into(),
        WorkspaceEnv::Wsl { distro } => format!("wsl:{distro}"),
        WorkspaceEnv::Ssh { host } => format!("ssh:{host}"),
    }
}
