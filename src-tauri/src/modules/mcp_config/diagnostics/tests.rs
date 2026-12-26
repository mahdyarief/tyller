use super::*;
use std::fs;
use tempfile::tempdir;

#[cfg(unix)]
#[test]
fn permissions_and_relative_paths_are_checked_again_on_refresh() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempdir().unwrap();
    let root = dir.path();
    let bin = root.join("bin");
    fs::create_dir(&bin).unwrap();
    let tool = bin.join("start");
    fs::write(&tool, "#!/bin/sh\ntouch launched\n").unwrap();
    let entry = json!({"command":"./start", "cwd":"bin"});
    for (mode, expected) in [(0o600, false), (0o700, true), (0o600, false)] {
        fs::set_permissions(&tool, fs::Permissions::from_mode(mode)).unwrap();
        let mut checks = Checks::new(root, Some(OsStr::new("bin")));
        for item in [
            entry.clone(),
            json!({"command":"start"}),
            json!({"command":tool}),
        ] {
            assert_eq!(checks.status(&item) == Status::Found, expected);
        }
        assert!(!root.join("launched").exists());
        assert!(!bin.join("launched").exists());
    }
}

#[test]
fn cwd_and_path_are_part_of_resolution() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let mut checks = Checks::new(root, None);
    assert!(matches!(
        checks.status(&json!({"command":"tool"})),
        Status::Unchecked(_)
    ));
    assert!(matches!(
        checks.status(&json!({"command":"./tool"})),
        Status::Missing(_)
    ));
    let absolute = checks.status(&json!({"command":root.join("absent")}));
    assert!(matches!(absolute, Status::Missing(reason) if reason.contains("Absolute")));
    assert!(matches!(
        checks.status(&json!({"command":"tool", "cwd":"missing"})),
        Status::Missing(_)
    ));
    let mut checks = Checks::new(root, Some(root.as_os_str()));
    let entry = json!({"command":"tool"});
    assert!(matches!(checks.status(&entry), Status::Missing(_)));
    assert_eq!(
        checks.status(&entry),
        checks.status(&json!({"command":"tool","args":["other"]}))
    );
    assert_eq!(checks.commands.len(), 1);
    checks.status(&json!({"command":"tool","cwd":"missing"}));
    assert_eq!(checks.commands.len(), 2);
    let mount = checks.status(&json!({"command":"/tmp/.mount_FAKE/tool"}));
    assert!(matches!(mount, Status::Missing(reason) if reason.contains("AppImage")));
}

#[test]
fn expansions_wrappers_and_disabled_tools_do_not_probe_paths() {
    let dir = tempdir().unwrap();
    let mut checks = Checks::new(dir.path(), Some(dir.path().as_os_str()));
    for entry in [
        json!({"command":"$TOKEN"}),
        json!({"command":"%TOKEN%"}),
        json!({"command":"~/bin/tool"}),
        json!({"command":"tool", "cwd":"${HOME}"}),
        json!({"command":"tool", "env":{"PATH":"FAKE"}}),
        json!({"command":"env", "args":["tool"]}),
        json!({"command":"/bin/bash", "args":["-c","touch launched"]}),
        json!({"command":"cmd.exe"}),
        json!({"command":"node script.js"}),
    ] {
        assert!(matches!(checks.status(&entry), Status::Unchecked(_)));
    }
    for entry in [json!({"enabled":false}), json!({"disabled":true})] {
        assert_eq!(checks.status(&entry), Status::Disabled);
    }
    assert!(checks.commands.is_empty());
}

#[test]
fn url_validation_is_local_and_distinguishes_invalid_syntax() {
    let valid = url_status(Some("https://example.invalid/server?token=FAKE%20VALUE"));
    let invalid = url_status(Some("https://[broken"));
    assert!(matches!(valid, Status::Unchecked(reason) if reason.contains("syntax checked")));
    assert!(matches!(invalid, Status::Unchecked(reason) if reason.contains("Invalid")));
    assert!(
        matches!(url_status(Some("file:///fake")), Status::Unchecked(reason) if reason.contains("Invalid"))
    );
}

#[test]
fn only_safe_fields_leave_the_host_across_agent_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let data = json!({"mcpServers": {
        "source": {"command":"./FAKE", "args":["FAKE"], "env":{"TOKEN":"FAKE"}},
        "remote": {"url":"https://user:FAKE@example.invalid/?token=FAKE", "headers":{"Authorization":"FAKE"}}
    }});
    fs::write(root.join(".mcp.json"), data.to_string()).unwrap();
    fs::write(
        root.join("opencode.json"),
        json!({"mcp":{"servers":{
            "source":{"command":["FAKE","argument"],"disabled":true}
        }}})
        .to_string(),
    )
    .unwrap();
    fs::create_dir(root.join(".codex")).unwrap();
    fs::write(
        root.join(".codex/config.toml"),
        "[mcp_servers.source]\ncommand = \"FAKE\"\n",
    )
    .unwrap();
    let result = inspect(root, Some(root.as_os_str())).unwrap();
    assert!(!result.to_string().contains("FAKE"));
    let rows = result.as_array().unwrap();
    assert_eq!(rows.len(), 4);
    for row in rows {
        assert_eq!(row.as_object().unwrap().len(), 4);
        assert!(row["reason"].is_string());
        assert!(row["name"].is_string());
        assert!(row["agent"].is_string());
        assert!(row["status"].is_string());
    }
    for (agent, name, status) in [
        ("claude", "remote", "Unchecked"),
        ("claude", "source", "Missing"),
        ("codex", "source", "Missing"),
        ("opencode", "source", "Disabled"),
    ] {
        assert!(rows.iter().any(|row| {
            row["agent"] == agent && row["name"] == name && row["status"] == status
        }));
    }
}

#[test]
fn work_is_bounded_per_refresh() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let servers: serde_json::Map<String, Value> = (0..=MAX_TOOLS)
        .map(|i| (i.to_string(), json!({"command":"same"})))
        .collect();
    fs::write(
        root.join(".mcp.json"),
        json!({"mcpServers": servers}).to_string(),
    )
    .unwrap();
    let rows = inspect(root, Some(root.as_os_str())).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), MAX_TOOLS);
    let long_path = "x".repeat(MAX_PATH_BYTES + 1);
    assert!(Checks::new(root, Some(OsStr::new(&long_path)))
        .path
        .is_none());
}

#[cfg(windows)]
#[test]
fn windows_extension_is_resolved_on_path() {
    let dir = tempdir().unwrap();
    fs::write(dir.path().join("tool.exe"), "").unwrap();
    let mut checks = Checks::new(dir.path(), Some(dir.path().as_os_str()));
    assert_eq!(checks.status(&json!({"command":"tool"})), Status::Found);
}
