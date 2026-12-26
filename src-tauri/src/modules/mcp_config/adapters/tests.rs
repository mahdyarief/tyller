use super::*;

fn file(page: &Value, agent: Agent) -> &Value {
    page["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["agent"] == agent.id())
        .unwrap()
}

fn change(root: &Path, agent: Agent, name: &str, edit: Value) -> Value {
    let page = read(root).unwrap();
    json!({"v":2,"agent":agent.id(),"revision":file(&page, agent)["revision"],
        "set":{name:edit}})
}

fn save(root: &Path, change: Value) -> Result<Value, String> {
    save_with_backup(root, &root.join("private"), &json!([change]))
}

#[test]
fn aliases_share_one_revision_and_unverified_agents_have_terminal_hints() {
    let dir = tempfile::tempdir().unwrap();
    let page = read(dir.path()).unwrap();
    assert_eq!(
        file(&page, Agent::Claude)["readers"],
        json!(["claude", "commandcode", "openclaude"])
    );
    assert_eq!(file(&page, Agent::Kilo)["readers"], json!(["kilo"]));
    assert_eq!(file(&page, Agent::Opencode)["readers"], json!(["opencode"]));
    for agent in ["pi", "grok"] {
        assert!(page["unsupported"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["agent"] == agent && v["hint"].as_str().unwrap().contains("terminal")));
    }
    for alias in ["commandcode", "openclaude", "pi", "grok"] {
        let mut request = change(
            dir.path(),
            Agent::Claude,
            "demo",
            json!({"fields":{"command":{"op":"replace","value":"node"}}}),
        );
        request["agent"] = json!(alias);
        assert!(save(dir.path(), request).is_err());
    }
}

#[test]
fn home_confirmation_is_per_file_and_applies_to_undo() {
    let dir = tempfile::tempdir().unwrap();
    let root = &check_root(dir.path()).unwrap();
    assert!(is_home(root, Some(&root.join("."))));
    assert!(!is_home(root, Some(&root.join("other"))));
    assert!(!is_home(root, None));
    let page = read_with_home(root, true).unwrap();
    for agent in Agent::ALL {
        let scope = if matches!(agent, Agent::Freebuff | Agent::Codex) {
            "global"
        } else {
            "project"
        };
        assert_eq!(file(&page, agent)["scope"], scope);
    }
    for agent in [Agent::Codex, Agent::Freebuff] {
        let path = root.join(agent.file(root));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let original = if agent == Agent::Codex {
            "# settings\n"
        } else {
            "{}"
        };
        std::fs::write(&path, original).unwrap();
        let apply = |changes: &Value| {
            save::save_at_scope(root, &root.join("private"), changes, &|| Ok(()), Some(root))
        };
        let mut request = change(
            root,
            agent,
            "demo",
            json!({"fields":{"command":{"op":"replace","value":"node"}}}),
        );
        request["allowShared"] = json!(true);
        assert!(apply(&json!([request])).unwrap_err().contains("global"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        request["allowGlobal"] = json!(true);
        let saved = apply(&json!([request])).unwrap();
        let mut undo = json!({"v":2,"agent":agent.id(),"undo":saved["results"][0]["undo"]});
        assert!(apply(&undo).unwrap_err().contains("global"));
        undo["allowGlobal"] = json!(true);
        apply(&undo).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    }
}

#[test]
fn freebuff_strict_json_and_remote_params_never_leave_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join(".agents/mcp.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    for input in [
        r#"{/* FAKE */"mcpServers":{}}"#,
        r#"{"mcpServers":{},}"#,
        r#"{"mcpServers":{"bad":{"url":"http://example.test","params":{"key":["FAKE"]}}}}"#,
    ] {
        std::fs::write(&path, input).unwrap();
        let page = read(root).unwrap();
        assert!(file(&page, Agent::Freebuff)["error"].is_string());
        assert!(!page.to_string().contains("FAKE"));
    }
    std::fs::write(&path,r#"{"mcpServers":{"api":{"type":"sse","url":"http://192.168.1.8/mcp?token=FAKE","params":{"key":"FAKE"},"headers":{"Authorization":"FAKE"}}}}"#).unwrap();
    let page = read(root).unwrap();
    assert!(!page.to_string().contains("FAKE"));
    assert_eq!(
        file(&page, Agent::Freebuff)["servers"]["api"]["transport"],
        "sse"
    );
    let mut edit = change(
        root,
        Agent::Freebuff,
        "api",
        json!({"fields":{"url":{"op":"replace","value":"http://192.168.1.9/mcp"}}}),
    );
    edit["allowShared"] = json!(true);
    assert!(!save(root, edit).unwrap_err().contains("FAKE"));
    let mut add = change(
        root,
        Agent::Freebuff,
        "new",
        json!({"fields":{"url":{"op":"replace","value":"http://192.168.1.8/mcp"}}}),
    );
    add["allowShared"] = json!(true);
    let result = save(root, add).unwrap();
    assert!(!result.to_string().contains("FAKE"));
    let data: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(data["mcpServers"]["new"]["type"], "http");
    assert_eq!(data["mcpServers"]["api"]["params"]["key"], "FAKE");
}

#[test]
fn kilo_and_opencode_use_native_paths_and_keep_unrelated_text() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir(root.join(".kilo")).unwrap();
    let kilo = r#"{"first":1,"mcp":{"old":{"type":"local","enabled":false,"command":["node","a b"],"environment":{"TOKEN":"FAKE"},"extra":42}},/* keep */"last":2}"#;
    let opencode = r#"{"first":1,"mcp":{"servers":{"old":{"type":"local","disabled":true,"command":["node","a b"],"environment":{"TOKEN":"FAKE"},"extra":42}}},/* keep */"last":2}"#;
    for (agent, primary, fallback, input) in [
        (Agent::Kilo, ".kilo/kilo.json", "kilo.json", kilo),
        (Agent::Opencode, "opencode.jsonc", "opencode.json", opencode),
    ] {
        std::fs::write(root.join(fallback), "{}").unwrap();
        let stale = change(
            root,
            agent,
            "old",
            json!({"fields":{"command":{"op":"replace","value":"deno"}}}),
        );
        std::fs::write(root.join(primary), input).unwrap();
        assert!(save(root, stale).is_err());
        let mut update = change(
            root,
            agent,
            "old",
            json!({"fields":{"command":{"op":"replace","value":"deno"}}}),
        );
        update["allowShared"] = json!(true);
        let page = save(root, update).unwrap();
        assert!(!page.to_string().contains("FAKE"));
        assert_eq!(file(&page, agent)["file"], primary);
        assert_eq!(file(&page, agent)["servers"]["old"]["command"], "deno");
        let updated = std::fs::read_to_string(root.join(primary)).unwrap();
        assert!(updated.contains("/* keep */"));
        assert!(updated.contains("\"extra\":42"));
        assert!(updated.contains("\"TOKEN\":\"FAKE\""));
        assert!(updated.find("first") < updated.find("last"));
        assert_eq!(std::fs::read_to_string(root.join(fallback)).unwrap(), "{}");
    }
}

#[test]
fn remote_copy_uses_native_headers_and_refuses_foreign_parameters() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let path = root.join(".agents/mcp.json");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, r#"{"mcpServers":{"docs":{"type":"http","url":"http://192.168.1.8/mcp","headers":{"Authorization":"FAKE"}},"private":{"type":"http","url":"http://192.168.1.8/mcp","params":{"key":"FAKE"}}}}"#).unwrap();
    let page = read(root).unwrap();
    let revision = &file(&page, Agent::Freebuff)["revision"];
    let copy = |name: &str| {
        change(
            root,
            Agent::Kilo,
            name,
            json!({"source":{"agent":"freebuff","name":name,"revision":revision}}),
        )
    };
    assert!(!save(root, copy("private")).unwrap_err().contains("FAKE"));
    assert!(!root.join("kilo.json").exists());
    let result = save(root, copy("docs")).unwrap();
    assert!(!result.to_string().contains("FAKE"));
    let raw: Value =
        serde_json::from_slice(&std::fs::read(root.join("kilo.json")).unwrap()).unwrap();
    assert_eq!(raw["mcp"]["docs"]["type"], "remote");
    assert_eq!(raw["mcp"]["docs"]["headers"]["Authorization"], "FAKE");
}

#[test]
fn unsupported_shapes_and_colliding_aliases_fail_closed() {
    for (agent, text) in [
        (
            Agent::Opencode,
            r#"{"mcp":{"old":{"type":"local","command":["node"]}}}"#,
        ),
        (
            Agent::Kilo,
            r#"{"mcp":{"old":{"type":"local","command":[]}}}"#,
        ),
        (
            Agent::Antigravity,
            r#"{"mcpServers":{"old":{"serverUrl":"http://a.test","url":"http://b.test"}}}"#,
        ),
        (
            Agent::Codex,
            "[mcp_servers.old]\nurl='http://a.test'\nhttp_headers={x='FAKE'}\nheaders={x='FAKE'}",
        ),
        (
            Agent::Claude,
            r#"{"mcpServers":{"old":{"type":"unknown","command":"FAKE"}}}"#,
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join(agent.file(root));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        let page = read(root).unwrap();
        assert!(file(&page, agent)["error"].is_string(), "{agent:?}");
        assert!(!page.to_string().contains("FAKE"));
    }
}
