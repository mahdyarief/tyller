//! A disposable project for the human's Coordinator terminal. Keep the
//! Space's own instructions and integrations untouched. The normal pane
//! control environment is inherited by MCP, never written to the project.
use super::{Launch, ShellControlEnv};
use crate::modules::agent_adapters::reach::{fixed_start, Reach, SERVER};
use std::{fs, path::Path, sync::Mutex};
use tempfile::TempDir;

pub(super) fn detected(argv: &[String]) -> bool {
    use tyller_pty_core::agent_detect::{default_agents, program_agent};
    program_agent(argv.iter().map(String::as_str), &default_agents()).as_deref() == Some("freebuff")
}

pub(super) fn project(
    snapshot: Option<&str>,
    launch: &Launch,
    control: Option<&ShellControlEnv>,
) -> Result<Option<TempDir>, String> {
    let Some(snapshot) = snapshot else {
        return Ok(None);
    };
    let valid = match launch.command.as_str() {
        "freebuff" => launch.argv.len() == 1,
        "freebuff-auth run auto" => {
            matches!(launch.argv.as_slice(), [_, run, auto] if run == "run" && auto == "auto")
        }
        _ => false,
    };
    if !launch.manual || launch.auto || !valid || !detected(&launch.argv) || !launch.env.is_empty()
    {
        return Err("unsupported_command".into());
    }
    let cli = control
        .and_then(|env| env.cli_path.as_deref())
        .filter(|p| Path::new(p).is_absolute())
        .ok_or("no_context")?;
    stage(cli, snapshot)
        .map(Some)
        .map_err(|_| "engine_stage_failed".into())
}

fn stage(cli: &str, snapshot: &str) -> std::io::Result<TempDir> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("tyller-coordinator-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    let dir = builder.tempdir()?;
    let config = serde_json::json!({"mcpServers":{(SERVER):{"command":cli,"args":["mcp"]}}});
    fs::create_dir(dir.path().join(".agents"))?;
    fs::write(dir.path().join(".agents/mcp.json"), config.to_string())?;
    let instructions = format!(
        "{}\nThis is a disposable coordinator directory. Wait for direct human input. \
         Delegate project changes to workers in the connected Space. Never send input to a \
         Freebuff terminal. Summarize results and decisions in task updates and show a short \
         handover for the person to save in Coordinator Memory. You cannot save memory.\n\n{snapshot}\n",
        fixed_start(Reach::Tools(cli))
    );
    let path = dir.path().join("AGENTS.md");
    fs::write(&path, instructions)?;
    let mut mode = path.metadata()?.permissions();
    mode.set_readonly(true);
    fs::set_permissions(path, mode)?;
    Ok(dir)
}

pub(super) fn cleanup(
    project: Option<TempDir>,
    wake: impl Fn() + Send + Sync + 'static,
) -> impl Fn() + Send + Sync {
    let project = Mutex::new(project);
    move || {
        drop(project.lock().unwrap_or_else(|e| e.into_inner()).take());
        wake()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn manual() -> Launch {
        Launch {
            command: "freebuff".into(),
            argv: vec!["/bin/freebuff".into()],
            env: vec![],
            manual: true,
            auto: false,
        }
    }

    #[test]
    fn one_pane_one_project_no_credentials_or_prompt() {
        // Match find_bundled_cli and the pane environment. A path beginning
        // with / alone has no drive prefix on Windows and fails is_absolute.
        let cli = crate::modules::fs::to_canon(
            std::env::current_exe()
                .unwrap()
                .with_file_name(format!("tyller-cli{}", std::env::consts::EXE_SUFFIX)),
        );
        let mut env = ShellControlEnv {
            address: "unused".into(),
            token: "unused".into(),
            pane_id: 2,
            cli_path: Some("tyller-cli".into()),
            cli_bin_dir: None,
        };
        assert_eq!(
            project(Some("fixture memory"), &manual(), Some(&env)).unwrap_err(),
            "no_context"
        );
        env.cli_path = Some(cli.clone());
        let a = project(Some("fixture memory"), &manual(), Some(&env))
            .unwrap()
            .unwrap();
        let b = stage(&cli, "").unwrap();
        let root = a.path().to_owned();
        assert_ne!(root, b.path());
        let cfg: serde_json::Value =
            serde_json::from_slice(&fs::read(root.join(".agents/mcp.json")).unwrap()).unwrap();
        assert_eq!(
            cfg,
            serde_json::json!({"mcpServers":{"tyller_pane":{"command":cli,"args":["mcp"]}}})
        );
        let text = fs::read_to_string(root.join("AGENTS.md")).unwrap();
        assert!(
            text.contains("agent_wait") && text.contains("agent_spawn") && !text.contains("unused")
        );
        assert!(text.contains("fixture memory"));
        assert!(root
            .join("AGENTS.md")
            .metadata()
            .unwrap()
            .permissions()
            .readonly());
        assert!(!fs::read_to_string(b.path().join("AGENTS.md"))
            .unwrap()
            .contains("fixture memory"));
        let exit = cleanup(Some(a), || {});
        exit();
        assert!(!root.exists() && b.path().exists());
    }

    #[test]
    fn no_worker_config_or_automatic_input() {
        let mut launch = manual();
        assert!(project(None, &launch, None).unwrap().is_none());
        assert_eq!(
            project(Some("fixture memory"), &launch, None).unwrap_err(),
            "no_context"
        );
        launch.argv.push("--trust-agents".into());
        assert_eq!(
            project(Some("fixture memory"), &launch, None).unwrap_err(),
            "unsupported_command"
        );
        launch.argv.pop();
        launch.command = "freebuff-auth run auto".into();
        launch.argv = vec!["/bin/freebuff-auth".into(), "run".into(), "auto".into()];
        assert_eq!(
            project(Some("fixture"), &launch, None).unwrap_err(),
            "no_context"
        );
        launch.argv.push("prompt".into());
        assert_eq!(
            project(Some("fixture"), &launch, None).unwrap_err(),
            "unsupported_command"
        );
        launch.argv.pop();
        launch.auto = true;
        assert_eq!(
            project(Some("fixture memory"), &launch, None).unwrap_err(),
            "unsupported_command"
        );
    }
}
