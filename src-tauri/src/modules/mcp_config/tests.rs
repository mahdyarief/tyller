use super::*;

const CONFIG_FILE: &str = ".mcp.json";
const BACKUP_FILE: &str = ".mcp.json.tyller-backup";

fn view(root: &Path, agent: &str) -> Result<Value, String> {
    let files = super::read(root)?["files"].take();
    let file = files
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["agent"] == agent);
    let file = file.unwrap();
    match file["error"].as_str() {
        Some(error) => Err(error.into()),
        None => Ok(json!({"revision": file["revision"], "servers": file["servers"]})),
    }
}

/// Claude's file alone.
fn read(root: &Path) -> Result<Value, String> {
    view(root, "claude")
}

fn change(root: &Path, agent: &str, set: Value, remove: Value) -> Value {
    let revision = view(root, agent).unwrap()["revision"].clone();
    json!({"v":2,"agent":agent,"revision":revision,"set":set,"remove":remove})
}

fn edit(entry: Value) -> Value {
    let fields: Map<String, Value> = entry
        .as_object()
        .unwrap()
        .iter()
        .map(|(field, value)| (field.clone(), json!({"op":"replace","value":value})))
        .collect();
    json!({"fields":fields})
}

fn save_as(root: &Path, agent: &str, revision: &str, servers: Value) -> Result<Value, String> {
    let set: Map<String, Value> = servers
        .as_object()
        .ok_or("invalid test input")?
        .iter()
        .map(|(name, value)| (name.clone(), edit(value.clone())))
        .collect();
    save_with_backup(
        root,
        &root.join("private"),
        &json!([{"v":2,"agent":agent,"revision":revision,"set":set}]),
    )?;
    view(root, agent)
}

fn save(root: &Path, revision: &str, servers: Value) -> Result<Value, String> {
    save_as(root, "claude", revision, servers)
}

fn pretty(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap();
    text.push('\n');
    text
}

fn sample() -> Value {
    json!({
        "foreignTop": {"keep": true},
        "mcpServers": {
            "local": {
                "command": "npx",
                "args": ["-y", "server"],
                "env": {"API_KEY": "sk-real", "DEBUG": "1"},
                "disabled": false
            },
            "remote": {
                "type": "http",
                "url": "https://example.test/mcp",
                "headers": {"Authorization": "Bearer real"}
            }
        }
    })
}

fn seeded() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), CONFIG_FILE, &pretty(&sample()));
    dir
}

#[test]
fn save_rejects_stale_revision() {
    let dir = seeded();
    let before = std::fs::read(dir.path().join(CONFIG_FILE)).unwrap();
    let err = save(
        dir.path(),
        "not-the-revision",
        json!({"a":{"command":"node"}}),
    )
    .unwrap_err();
    assert!(err.contains("stale"), "{err}");
    assert_eq!(std::fs::read(dir.path().join(CONFIG_FILE)).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn rejects_symlinked_config_and_root() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("real.json");
    std::fs::write(&target, pretty(&sample())).unwrap();
    symlink(&target, dir.path().join(CONFIG_FILE)).unwrap();
    assert!(read(dir.path()).unwrap_err().contains("symlink"));
    let rev = String::new();
    assert!(save(dir.path(), &rev, json!({"a":{"command":"node"}}))
        .unwrap_err()
        .contains("symlink"));
    assert_eq!(std::fs::read_to_string(&target).unwrap(), pretty(&sample()));

    let linked_root = outside.path().join("root-link");
    symlink(dir.path(), &linked_root).unwrap();
    assert!(read(&linked_root).unwrap_err().contains("symlink"));
}

#[test]
fn rejects_oversized_config_and_result() {
    let dir = tempfile::tempdir().unwrap();
    let big = format!(
        "{{\"mcpServers\":{{\"x\":{{\"command\":\"{}\"}}}}}}",
        "a".repeat(MAX_BYTES)
    );
    std::fs::write(dir.path().join(CONFIG_FILE), big).unwrap();
    assert!(read(dir.path()).unwrap_err().contains("byte limit"));

    let fresh = tempfile::tempdir().unwrap();
    let err = save(
        fresh.path(),
        view(fresh.path(), "claude").unwrap()["revision"]
            .as_str()
            .unwrap(),
        json!({"s": {"command": "node", "args": ["a".repeat(MAX_BYTES)]}}),
    )
    .unwrap_err();
    assert!(err.contains("byte limit"), "{err}");
    assert!(!fresh.path().join(CONFIG_FILE).exists());
}

#[test]
fn missing_file_reads_empty_and_first_save_creates_it() {
    let dir = tempfile::tempdir().unwrap();
    let view = read(dir.path()).unwrap();
    assert_eq!(view["servers"], json!({}));
    assert_eq!(view["revision"].as_str().unwrap().len(), 64);
    let saved = save(
        dir.path(),
        view["revision"].as_str().unwrap(),
        json!({"s": {"command": "node", "args": ["a"]}}),
    )
    .unwrap();
    assert_eq!(saved["servers"]["s"]["present"], json!(["command", "args"]));
    assert!(dir.path().join(CONFIG_FILE).exists());
    assert!(!dir.path().join("private").join(BACKUP_FILE).exists());
    assert_eq!(read(dir.path()).unwrap(), saved);
}

#[test]
fn unchanged_save_does_not_rewrite_or_back_up() {
    let dir = seeded();
    let view = read(dir.path()).unwrap();
    let change = change(
        dir.path(),
        "claude",
        json!({"remote":{"fields":{"headers":{"op":"keep"}}}}),
        json!([]),
    );
    save_with_backup(dir.path(), &dir.path().join("private"), &json!([change])).unwrap();
    let saved = read(dir.path()).unwrap();
    assert_eq!(saved, view);
    assert!(!dir.path().join("private").join(BACKUP_FILE).exists());
    assert_eq!(
        std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap(),
        pretty(&sample())
    );
}

#[test]
fn rejects_malformed_json_and_invalid_servers() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(CONFIG_FILE), "{not json").unwrap();
    assert!(read(dir.path()).is_err());

    std::fs::write(dir.path().join(CONFIG_FILE), "{\"mcpServers\": []}").unwrap();
    assert!(read(dir.path()).is_err());

    let seeded_dir = seeded();
    let view = read(seeded_dir.path()).unwrap();
    let rev = view["revision"].as_str().unwrap();
    let before = std::fs::read(seeded_dir.path().join(CONFIG_FILE)).unwrap();
    assert!(save(seeded_dir.path(), rev, json!(["not", "object"])).is_err());
    assert!(save(
        seeded_dir.path(),
        rev,
        json!({"s": {"command": "node", "env": {"K": 1}}})
    )
    .is_err());
    assert!(save(
        seeded_dir.path(),
        rev,
        json!({"s": {"command": "node", "args": [1]}})
    )
    .is_err());
    assert!(save(seeded_dir.path(), rev, json!({"": {"command": "node"}})).is_err());
    assert_eq!(
        std::fs::read(seeded_dir.path().join(CONFIG_FILE)).unwrap(),
        before
    );
}

struct Fixture {
    agent: &'static str,
    file: &'static str,
    text: &'static str,
    /// `text` after adding `new` and changing the command of `old` to deno.
    edited: &'static str,
    /// `text` after removing `old`.
    removed: &'static str,
}

const FIXTURES: [Fixture; 5] = [
    Fixture {
        agent: "claude",
        file: ".mcp.json",
        text: "{\n    \"mine\": [1,2],\n    \"mcpServers\": {\n        \"old\": { \"command\": \"node\", \"env\": {\"KEY\": \"sk-real\"} }\n    }\n}\n",
        edited: "{\n    \"mine\": [1,2],\n    \"mcpServers\": {\n        \"old\": { \"command\": \"deno\", \"env\": {\"KEY\": \"sk-real\"} },\n        \"new\": {\n          \"args\": [\n            \"-y\",\n            \"tool\"\n          ],\n          \"command\": \"npx\"\n        }\n    }\n}\n",
        removed: "{\n    \"mine\": [1,2],\n    \"mcpServers\": {\n    }\n}\n",
    },
    Fixture {
        agent: "codex",
        file: ".codex/config.toml",
        text: "# my settings\nmodel = \"x\" # keep\n\n# about old\n[mcp_servers.old]\ncommand = \"node\" # runs it\n\n[mcp_servers.old.env]\nKEY = \"sk-real\"\n\n# last\n[profiles.a]\nmodel = \"y\"\n",
        edited: "# my settings\nmodel = \"x\" # keep\n\n# about old\n[mcp_servers.old]\ncommand = \"deno\" # runs it\n\n[mcp_servers.old.env]\nKEY = \"sk-real\"\n\n[mcp_servers.new]\nargs = [\"-y\", \"tool\"]\ncommand = \"npx\"\n\n# last\n[profiles.a]\nmodel = \"y\"\n",
        removed: "# my settings\nmodel = \"x\" # keep\n\n# about old\n\n# last\n[profiles.a]\nmodel = \"y\"\n",
    },
    Fixture {
        agent: "antigravity",
        file: ".agents/mcp_config.json",
        text: "{\n  // about old\n  \"mcpServers\": {\n    \"old\": {\"command\": \"node\", \"env\": {\"KEY\": \"sk-real\"}}, // note\n  },\n}\n",
        edited: "{\n  // about old\n  \"mcpServers\": {\n    \"old\": {\"command\": \"deno\", \"env\": {\"KEY\": \"sk-real\"}}, // note\n    \"new\": {\n      \"args\": [\n        \"-y\",\n        \"tool\"\n      ],\n      \"command\": \"npx\"\n    }\n  },\n}\n",
        removed: "{\n  // about old\n  \"mcpServers\": {\n     // note\n  },\n}\n",
    },
    Fixture {
        agent: "freebuff",
        file: ".agents/mcp.json",
        text: "{\"mcpServers\":{\"old\":{\"command\":\"node\",\"env\":{\"KEY\":\"$KEY\"}}},\"z\":null}",
        edited: "{\"mcpServers\":{\"old\":{\"command\":\"deno\",\"env\":{\"KEY\":\"$KEY\"}},\n  \"new\": {\n    \"args\": [\n      \"-y\",\n      \"tool\"\n    ],\n    \"command\": \"npx\"\n  }\n},\"z\":null}",
        removed: "{\"mcpServers\":{},\"z\":null}",
    },
    Fixture {
        agent: "opencode",
        file: "opencode.jsonc",
        text: "{\n  /* top */\n  \"mcp\": {\n    \"servers\": {\n      \"other\": {\"type\": \"remote\", \"url\": \"https://o.test\"},\n      // about old\n      \"old\": {\n        \"type\": \"local\",\n        \"command\": [\"node\"],\n        \"environment\": {\"KEY\": \"sk-real\"}, // key\n        \"enabled\": true\n      } // end\n    }\n  }\n}\n",
        edited: "{\n  /* top */\n  \"mcp\": {\n    \"servers\": {\n      \"other\": {\"type\": \"remote\", \"url\": \"https://o.test\"},\n      // about old\n      \"old\": {\n        \"type\": \"local\",\n        \"command\": [\n          \"deno\"\n        ],\n        \"environment\": {\"KEY\": \"sk-real\"}, // key\n        \"enabled\": true\n      }, // end\n      \"new\": {\n        \"command\": [\n          \"npx\",\n          \"-y\",\n          \"tool\"\n        ],\n        \"type\": \"local\"\n      }\n    }\n  }\n}\n",
        removed: "{\n  /* top */\n  \"mcp\": {\n    \"servers\": {\n      \"other\": {\"type\": \"remote\", \"url\": \"https://o.test\"}\n      // about old\n       // end\n    }\n  }\n}\n",
    },
];

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    #[cfg(unix)]
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600)).unwrap();
}

#[test]
fn each_agent_adds_edits_and_removes_and_keeps_the_rest() {
    for f in FIXTURES {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, f.file, f.text);
        let text = || std::fs::read_to_string(root.join(f.file)).unwrap();
        let shown = view(root, f.agent).unwrap();
        let old = &shown["servers"]["old"];
        assert_eq!(old["command"], json!("node"), "{}", f.agent);
        assert!(old["present"].as_array().unwrap().contains(&json!("env")));
        assert!(old.get("type").is_none(), "{}", f.agent);

        let revision = shown["revision"].as_str().unwrap();
        let no_op = change(
            root,
            f.agent,
            json!({"old":{"fields":{"env":{"op":"keep"}}}}),
            json!([]),
        );
        save_with_backup(root, &root.join("private"), &json!([no_op])).unwrap();
        assert_eq!(text(), f.text);
        let next = change(
            root,
            f.agent,
            json!({"old":edit(json!({"command":"deno"})),"new":edit(json!({"command":"npx","args":["-y","tool"]}))}),
            json!([]),
        );
        save_with_backup(root, &root.join("private"), &json!([next])).unwrap();
        assert_eq!(text(), f.edited, "{}", f.agent);
        let backup = format!("private/{}.tyller-backup", f.file.replace('/', "_"));
        assert_eq!(std::fs::read_to_string(root.join(backup)).unwrap(), f.text);

        assert!(
            save_as(root, f.agent, revision, json!({"old":{"command":"node"}}))
                .unwrap_err()
                .contains("stale")
        );

        write(root, f.file, f.text);
        let remove = change(root, f.agent, json!({}), json!(["old"]));
        save_with_backup(root, &root.join("private"), &json!([remove])).unwrap();
        assert_eq!(text(), f.removed, "{}", f.agent);
    }
}

#[test]
fn one_save_makes_the_files_of_several_agents() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let entry = json!({"url": "https://docs.test/mcp", "headers": {"X-Key": "v"}});
    let agents = ["claude", "codex", "antigravity", "opencode"];
    let changes: Vec<Value> = agents
        .iter()
        .map(|agent| change(root, agent, json!({"docs":edit(entry.clone())}), json!([])))
        .collect();
    save_with_backup(root, &root.join("private"), &json!(changes)).unwrap();
    for agent in agents {
        let shown = view(root, agent).unwrap();
        assert_eq!(
            shown["servers"]["docs"],
            json!({"url":"https://docs.test","group":0,"present":["url","headers"],"transport":"http","other":false}),
            "{agent}"
        );
    }
    let json_at = |file: &str| -> Value {
        serde_json::from_slice(&std::fs::read(root.join(file)).unwrap()).unwrap()
    };
    assert_eq!(json_at(".mcp.json")["mcpServers"]["docs"]["type"], "http");
    assert_eq!(
        json_at(".agents/mcp_config.json")["mcpServers"]["docs"]["serverUrl"],
        "https://docs.test/mcp"
    );
    assert_eq!(
        json_at("opencode.json")["mcp"]["servers"]["docs"]["type"],
        "remote"
    );
    assert_eq!(
        std::fs::read_to_string(root.join(".codex/config.toml")).unwrap(),
        "[mcp_servers.docs]\nhttp_headers = { X-Key = \"v\" }\nurl = \"https://docs.test/mcp\"\n"
    );
}

#[test]
fn a_refused_change_writes_none_of_the_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let set = |agent: &str, name: &str, entry: Value| {
        change(root, agent, json!({name:edit(entry)}), json!([]))
    };
    let good = set("claude", "docs", json!({"command": "npx"}));
    for bad in [
        set(
            "freebuff",
            "docs",
            json!({"url": "https://docs.test/mcp", "command":"node"}),
        ),
        set("codex", "a.b", json!({"command": "npx"})),
        set(
            "codex",
            "docs",
            json!({"command": "npx", "env": {"K": false}}),
        ),
        json!({"agent": "codex", "revision": "old", "set": {}}),
        json!({"agent": "pi", "revision": "", "set": {}}),
        good.clone(),
    ] {
        save_with_backup(root, &root.join("private"), &json!([good, bad])).unwrap_err();
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 0, "{bad}");
    }
}

#[test]
fn a_bad_file_is_named_and_does_not_hide_the_others() {
    for f in FIXTURES {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(root, f.file, "key = \"sk-real\" oops");
        let error = view(root, f.agent).unwrap_err();
        assert!(error.contains(f.file), "{error}");
        assert!(!error.contains("sk-real"), "{error}");
        let others = super::read(root).unwrap()["files"].take();
        let bad = others
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f.get("error").is_some());
        assert_eq!(bad.count(), 1);
        let revision = String::new();
        save_as(root, f.agent, &revision, json!({"a": {"command": "b"}})).unwrap_err();
        assert_eq!(
            std::fs::read_to_string(root.join(f.file)).unwrap(),
            "key = \"sk-real\" oops"
        );
    }
}

#[cfg(unix)]
#[test]
fn refuses_a_symlinked_file_or_folder_of_every_agent() {
    use std::os::unix::fs::symlink;
    let entry = || json!({"a": {"command": "b"}});
    for f in FIXTURES {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let target = outside.path().join("real");
        std::fs::write(&target, f.text).unwrap();
        let path = dir.path().join(f.file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        symlink(&target, &path).unwrap();
        let revision = String::new();
        let error = save_as(dir.path(), f.agent, &revision, entry()).unwrap_err();
        assert!(error.contains("symlink"), "{error}");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), f.text);
    }
    for (agent, folder) in [("codex", ".codex"), ("freebuff", ".agents")] {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        symlink(outside.path(), dir.path().join(folder)).unwrap();
        let error = save_as(dir.path(), agent, "", entry()).unwrap_err();
        assert!(error.contains("symlink"), "{error}");
        assert_eq!(std::fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}

#[test]
fn a_comment_above_the_first_section_outlives_it() {
    let mut doc = Doc::toml("# header\n[mcp_servers.a]\ncommand = \"x\"\n").unwrap();
    doc.remove(&["mcp_servers", "a"]).unwrap();
    assert_eq!(doc.text(), "# header\n");
    let mut doc = Doc::toml("mcp_servers = { a = { command = \"x\" } } # one line\n").unwrap();
    doc.set(&["mcp_servers", "b"], &json!({"command": "y"}))
        .unwrap();
    assert_eq!(doc.value().unwrap()["mcp_servers"]["b"]["command"], "y");
    assert!(doc.text().ends_with("# one line\n"));
}

#[test]
fn json_edits_survive_odd_layouts() {
    for text in [
        "{}",
        "{ // only a note\n}",
        "{\"a\": 1 /* , } */ }",
        "{\"a\": \"// no \\\" comment\",}",
        "{\r\n\t\"a\": [1, 2,],\r\n}",
    ] {
        let mut doc = Doc::json(text, true).unwrap();
        let before = doc.value().unwrap();
        doc.set(&["k", "n"], &json!({"deep": ["x"]})).unwrap();
        assert_eq!(
            doc.value().unwrap()["k"]["n"],
            json!({"deep": ["x"]}),
            "{text}"
        );
        doc.remove(&["k"]).unwrap();
        let mut expected = before;
        expected.remove("k");
        assert_eq!(doc.value().unwrap(), expected, "{text}");
    }
    for bad in ["", "[]", "{,}", "{\"a\": 1,,}", "{ /* open }", "{\"a\" 1}"] {
        assert!(Doc::json(bad, true).is_err(), "{bad}");
    }
    assert!(Doc::json("{} // no", false).is_err());
}

#[cfg(unix)]
#[test]
fn saves_and_reads_through_a_symlinked_ancestor() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    std::fs::create_dir(&root).unwrap();
    let link = dir.path().join("alias");
    std::os::unix::fs::symlink(dir.path(), &link).unwrap();
    let project = link.join("project");
    let empty = read(&project).unwrap();
    let saved = save(
        &project,
        empty["revision"].as_str().unwrap(),
        json!({"s": {"command": "node"}}),
    )
    .unwrap();
    assert_eq!(saved["servers"]["s"]["present"], json!(["command"]));
    assert_eq!(read(&root).unwrap(), saved);
    assert_eq!(read(&project).unwrap(), saved);
    let updated = save(
        &project,
        saved["revision"].as_str().unwrap(),
        json!({"s": {"command": "python"}}),
    )
    .unwrap();
    assert_ne!(updated["revision"], saved["revision"]);
    assert!(root.join("private").join(BACKUP_FILE).is_file());
}

#[cfg(unix)]
#[test]
fn refuses_symlinks_below_a_root_with_a_symlinked_ancestor() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    let outside = dir.path().join("outside");
    std::fs::create_dir(&root).unwrap();
    std::fs::create_dir(&outside).unwrap();
    let alias = dir.path().join("alias");
    symlink(dir.path(), &alias).unwrap();
    let project = alias.join("project");
    let revision = view(&project, "codex").unwrap()["revision"].clone();
    symlink(&outside, root.join(".codex")).unwrap();
    assert!(view(&project, "codex").unwrap_err().contains("symlink"));
    let error = save_as(
        &project,
        "codex",
        revision.as_str().unwrap(),
        json!({"s": {"command": "node"}}),
    )
    .unwrap_err();
    assert!(error.contains("symlink"));
    assert!(!outside.join("config.toml").exists());
}

#[cfg(unix)]
#[test]
fn rejects_retargeted_ancestors_and_protected_physical_paths() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let alias = dir.path().join("alias");
    let project = alias.join("project");
    for parent in ["one", "two", ".git"] {
        std::fs::create_dir_all(dir.path().join(parent).join("project")).unwrap();
    }
    symlink(dir.path().join("one"), &alias).unwrap();
    let empty = read(&project).unwrap();
    std::fs::remove_file(&alias).unwrap();
    symlink(dir.path().join("two"), &alias).unwrap();
    let error = save(
        &project,
        empty["revision"].as_str().unwrap(),
        json!({"s": {"command": "node"}}),
    )
    .unwrap_err();
    assert!(error.contains("stale"));
    assert!(!project.join(CONFIG_FILE).exists());
    std::fs::remove_file(&alias).unwrap();
    symlink(dir.path().join(".git"), &alias).unwrap();
    assert!(read(&project).unwrap_err().contains("protected folder"));
}

#[cfg(unix)]
#[test]
fn refuses_hard_links() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::write(root.join(CONFIG_FILE), "{}").unwrap();
    std::fs::hard_link(root.join(CONFIG_FILE), root.join("other")).unwrap();
    assert!(read(root).is_err());
}

#[cfg(unix)]
#[test]
fn private_backups_reject_shared_targets_and_swapped_directories() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let root = check_root(dir.path()).unwrap();
    let private = root.join("private");
    write_backup(&private, CONFIG_FILE, b"fixture").unwrap();
    let file = private.join(BACKUP_FILE);
    assert_eq!(file.metadata().unwrap().mode() & 0o777, 0o600);
    assert_eq!(private.metadata().unwrap().mode() & 0o777, 0o700);
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(write_backup(&private, CONFIG_FILE, b"changed").is_err());
    let stage = file_io::stage(&private.join("next"), b"fixture", true).unwrap();
    std::fs::rename(&private, root.join("moved")).unwrap();
    std::fs::create_dir(&private).unwrap();
    assert!(stage.publish().is_err());
    assert!(!root.join("moved/next").exists());
    assert!(read(&root.join(".git")).is_err());
}

#[test]
fn projection_hides_all_opaque_values_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let entry = json!({"url":"https://u:FAKE@example.test/mcp?key=FAKE#FAKE","headers":{"Authorization":"FAKE"},"env":{"VAR":"FAKE"},"params":{"nested":[["FAKE"]]},"cwd":"/FAKE","token":42});
    let local = json!({"command":"sh -c FAKE","args":["--TOKEN","FAKE","--Key=FAKE","https%3A%2F%2Fexample.test%3Fkey%3DFAKE"]});
    write(
        root,
        CONFIG_FILE,
        &json!({"mcpServers":{"local":local,"remote":entry}}).to_string(),
    );
    let page = super::read(root).unwrap();
    assert!(!page.to_string().contains("FAKE"));
    assert_eq!(
        page["files"][0]["servers"]["remote"]["url"],
        "https://example.test"
    );
    write(root, CONFIG_FILE, r#"{"mcpServers":{"FAKE":{"args":[1]}}}"#);
    write(
        root,
        ".codex/config.toml",
        "[mcp_servers.FAKE]\nargs = FAKE",
    );
    assert!(!super::read(root).unwrap().to_string().contains("FAKE"));
}

#[test]
fn copies_on_host_and_rejects_invented_or_stale_references() {
    let dir = seeded();
    let root = dir.path();
    let source = read(root).unwrap();
    let reference = json!({"name":"local","agent":"claude","revision":source["revision"]});
    let mut copy = change(
        root,
        "codex",
        json!({"local":{"source":reference}}),
        json!([]),
    );
    let save = |copy: &Value| save_with_backup(root, &root.join("private"), &json!([copy]));
    let mut invented = copy.clone();
    invented["set"]["local"]["source"]["name"] = json!("FAKE");
    assert!(!save(&invented).unwrap_err().contains("FAKE"));
    invented["set"]["local"]["source"]["name"] = json!("local");
    invented["set"]["local"]["source"]["revision"] = json!("FAKE");
    assert!(save(&invented).is_err());
    let page = save(&copy).unwrap();
    assert!(!page.to_string().contains("sk-real"));
    let raw = std::fs::read_to_string(root.join(".codex/config.toml")).unwrap();
    assert!(raw.contains("sk-real"));
    assert!(save(&copy).is_err());
    copy["revision"] = page["files"][1]["revision"].clone();
    assert!(save(&copy).is_err());
    assert!(
        save(&json!({"agent":"claude","set":source["servers"],"revision":source["revision"]}))
            .is_err()
    );
}

#[test]
fn endpoint_change_requires_explicit_authorization_retention() {
    for keep in [false, true] {
        let dir = seeded();
        let root = dir.path();
        let mut update = change(
            root,
            "claude",
            json!({"remote":{"keepAuthorization":keep,"fields":{"url":{"op":"replace","value":"https://new.test?key=FAKE"}}},"local":{"fields":{"env":{"op":"replace","value":{"API_KEY":"********"}}}}}),
            json!([]),
        );
        update["allowShared"] = json!(true);
        let page = save_with_backup(root, &root.join("private"), &json!([update])).unwrap();
        assert!(!page.to_string().contains("FAKE"));
        let stored: Value =
            serde_json::from_slice(&std::fs::read(root.join(CONFIG_FILE)).unwrap()).unwrap();
        assert_eq!(
            stored["mcpServers"]["remote"]["headers"]
                .get("Authorization")
                .is_some(),
            keep
        );
        assert_eq!(stored["mcpServers"]["local"]["env"]["API_KEY"], "********");
    }
}

#[cfg(unix)]
#[test]
fn shared_config_requires_consent_and_keeps_mode() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let dir = seeded();
    let path = dir.path().join(CONFIG_FILE);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let mut change = change(
        dir.path(),
        "claude",
        json!({"local":{"fields":{"args":{"op":"clear"}}}}),
        json!([]),
    );
    let save = |change: &Value| {
        save_with_backup(dir.path(), &dir.path().join("private"), &json!([change]))
    };
    assert!(save(&change).unwrap_err().contains("shared"));
    change["allowShared"] = json!(true);
    save(&change).unwrap();
    assert_eq!(path.metadata().unwrap().mode() & 0o777, 0o644);
    let raw = std::fs::read_to_string(&path).unwrap();
    assert!(raw.contains("Bearer real"));
    assert!(raw.contains("sk-real"));
}

#[test]
fn grant_revoked_after_prepare_refuses_write() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let change = change(
        root,
        "claude",
        json!({"a":edit(json!({"command":"node"}))}),
        json!([]),
    );
    let outcome = save::save_authorized(root, &root.join("private"), &json!([change]), &|| {
        Err("Space access changed".into())
    });
    assert_eq!(outcome.unwrap()["results"][0]["status"], "failed");
    assert!(!root.join(CONFIG_FILE).exists());
}

#[test]
fn duplicate_keys_refused_in_nested_objects() {
    for text in [r#"{"x":{"k":1,"k":2}}"#, r#"{"x":[{"k":1,"\u006b":2}]}"#] {
        assert!(Doc::json(text, false).is_err());
    }
    assert!(Doc::toml("key=1\nkey=2").is_err());
}

#[test]
fn second_backup_failure_prevents_first_removal() {
    let added_file = ".agents/mcp_config.json";
    // Additions stage before removals, but results follow the request order.
    for (blocked, intact, failed) in [(added_file, CONFIG_FILE, 1), (CONFIG_FILE, added_file, 0)] {
        let dir = seeded();
        let root = dir.path();
        write(root, added_file, "{}");
        let backup = check_root(root).unwrap().join("private");
        // Use the platform's private backup permissions before blocking one path.
        write_backup(&backup, intact, b"previous").unwrap();
        std::fs::create_dir(file_io::backup_file(&backup, blocked)).unwrap();
        let remove = change(root, "claude", json!({}), json!(["local"]));
        let add = change(
            root,
            "antigravity",
            json!({"new":edit(json!({"command":"node"}))}),
            json!([]),
        );
        let result = save_with_backup(root, &backup, &json!([remove, add])).unwrap();
        assert_eq!(result["results"][failed]["status"], "failed");
        assert_eq!(result["results"][1 - failed]["status"], "pending");
        assert_eq!(
            std::fs::read(file_io::backup_file(&backup, intact)).unwrap(),
            b"previous"
        );
        assert_eq!(
            std::fs::read_to_string(root.join(CONFIG_FILE)).unwrap(),
            pretty(&sample())
        );
        assert_eq!(
            std::fs::read_to_string(root.join(added_file)).unwrap(),
            "{}"
        );
    }
}

#[test]
fn guarded_restore_rejects_later_edits() {
    let dir = seeded();
    let root = dir.path();
    let backup = root.join("private");
    let mut change = change(
        root,
        "claude",
        json!({"local":edit(json!({"command":"deno"}))}),
        json!([]),
    );
    change["allowShared"] = json!(true);
    let saved = save_with_backup(root, &backup, &json!([change])).unwrap();
    let undo = json!({"v":2,"agent":"claude","undo":saved["results"][0]["undo"]});
    let path = root.join(CONFIG_FILE);
    let published = std::fs::read(&path).unwrap();
    std::fs::write(&path, "{}").unwrap();
    assert!(save_with_backup(root, &backup, &undo).is_err());
    std::fs::write(&path, published).unwrap();
    save_with_backup(root, &backup, &undo).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), pretty(&sample()));
    assert!(save_with_backup(root, &backup, &undo).is_err());
}

#[test]
fn interrupted_move_preserves_source() {
    let dir = seeded();
    let root = dir.path();
    let mut remove = change(root, "claude", json!({}), json!(["local"]));
    remove["allowShared"] = json!(true);
    let source = json!({"agent":"claude","name":"local","revision":remove["revision"]});
    let copy = change(root, "codex", json!({"local":{"source":source}}), json!([]));
    let result =
        save::save_authorized(root, &root.join("private"), &json!([remove, copy]), &|| {
            if root.join(".codex/config.toml").exists() {
                Err("Space access changed".into())
            } else {
                Ok(())
            }
        })
        .unwrap();
    assert_eq!(result["results"][0]["status"], "failed");
    assert_eq!(result["results"][1]["status"], "saved");
    assert_eq!(
        std::fs::read_to_string(root.join(CONFIG_FILE)).unwrap(),
        pretty(&sample())
    );
}

#[test]
fn opaque_differences_do_not_collapse_shared_tools() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        CONFIG_FILE,
        r#"{"mcpServers":{"api":{"command":"node","args":["--TOKEN","FAKE"],"env":{"K":"FAKE1"}}}}"#,
    );
    write(root,".codex/config.toml","[mcp_servers.api]\ncommand=\"node\"\nargs=[\"--TOKEN\",\"FAKE\"]\n[mcp_servers.api.env]\nK=\"FAKE2\"");
    let view = super::read(root).unwrap();
    assert!(!view.to_string().contains("FAKE"));
    assert_ne!(
        view["files"][0]["servers"]["api"]["group"],
        view["files"][1]["servers"]["api"]["group"]
    );
}

#[test]
fn rejects_changes_on_disk_during_publication() {
    let dir = seeded();
    let root = dir.path();
    let path = root.join(CONFIG_FILE);
    let mut change = change(
        root,
        "claude",
        json!({"local":edit(json!({"command":"deno"}))}),
        json!([]),
    );
    change["allowShared"] = json!(true);
    let result = save::save_authorized(root, &root.join("private"), &json!([change]), &|| {
        std::fs::write(&path, "{}").unwrap();
        Ok(())
    })
    .unwrap();
    assert_eq!(result["results"][0]["status"], "failed");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "{}");
}

#[test]
fn replacing_an_existing_variant_copies_host_credentials_and_preserves_target_options() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        CONFIG_FILE,
        r#"{"mcpServers":{"api":{"url":"https://example.test/mcp?token=FAKE","headers":{"Authorization":"FAKE"}}}}"#,
    );
    write(root,".codex/config.toml","[mcp_servers.api]\nurl='https://old.test'\nenabled=false\nstartup_timeout_sec=9\nhttp_headers={Authorization='OLD',X_OLD='OLD'}\n");
    let source = read(root).unwrap();
    let action =
        json!({"replaceVariant":{"agent":"claude","name":"api","revision":source["revision"]}});
    let request = change(root, "codex", json!({"api":action}), json!([]));
    let save = |request: &Value| save_with_backup(root, &root.join("private"), &json!([request]));
    let mut unguarded = request.clone();
    unguarded["set"]["api"] = json!({"source":action["replaceVariant"]});
    assert!(save(&unguarded).is_err());
    let mut mixed = request.clone();
    mixed["set"]["api"]["fields"] = json!({"url":{"op":"clear"}});
    assert!(save(&mixed).is_err());
    let mut absent = change(root, "opencode", json!({"api":action}), json!([]));
    assert!(save(&absent).is_err());
    absent["set"]["api"]["replaceVariant"]["agent"] = json!("opencode");
    assert!(save(&absent).is_err());
    let mut stale = request.clone();
    stale["revision"] = json!("FAKE");
    assert!(save(&stale).unwrap_err().contains("stale revision"));
    stale = request.clone();
    stale["set"]["api"]["replaceVariant"]["revision"] = json!("FAKE");
    assert!(save(&stale).unwrap_err().contains("stale revision"));
    let result = save(&request).unwrap();
    assert!(!result.to_string().contains("FAKE"));
    let raw = std::fs::read_to_string(root.join(".codex/config.toml")).unwrap();
    let stored: Value = toml::from_str(&raw).unwrap();
    assert_eq!(stored["mcp_servers"]["api"]["enabled"], false);
    assert_eq!(stored["mcp_servers"]["api"]["startup_timeout_sec"], 9);
    assert_eq!(
        stored["mcp_servers"]["api"]["http_headers"],
        json!({"Authorization":"FAKE"})
    );
    assert_eq!(
        stored["mcp_servers"]["api"]["url"],
        "https://example.test/mcp?token=FAKE"
    );
    assert!(save(&request).is_err());
}

#[test]
fn replacement_rechecks_the_source_while_publishing_and_refuses_unsupported_transport() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let original = "[mcp_servers.api]\ncommand='node'\n";
    write(root, ".codex/config.toml", original);
    write(
        root,
        CONFIG_FILE,
        r#"{"mcpServers":{"api":{"type":"sse","url":"https://example.test/mcp?token=FAKE"}}}"#,
    );
    let request = || {
        change(
            root,
            "codex",
            json!({"api":{"replaceVariant":{"agent":"claude","name":"api","revision":read(root).unwrap()["revision"]}}}),
            json!([]),
        )
    };
    let error = save_with_backup(root, &root.join("private"), &json!([request()])).unwrap_err();
    assert!(error.contains("SSE"));
    assert!(!error.contains("FAKE"));
    write(
        root,
        CONFIG_FILE,
        r#"{"mcpServers":{"api":{"command":"deno","args":["--key=FAKE"]}}}"#,
    );
    let outcome = save::save_authorized(root, &root.join("private"), &json!([request()]), &|| {
        write(root, CONFIG_FILE, "{}");
        Ok(())
    })
    .unwrap();
    assert_eq!(outcome["results"][0]["status"], "failed");
    assert_eq!(
        std::fs::read_to_string(root.join(".codex/config.toml")).unwrap(),
        original
    );
}

#[test]
fn compared_fields_identify_hidden_changes_without_values() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        CONFIG_FILE,
        r#"{"mcpServers":{"local":{"command":"node","args":["FAKE1"],"env":{"TOKEN":"FAKE1","SAME":"FAKE"},"extra":"FAKE1"},"remote":{"url":"https://example.test/mcp?token=FAKE","headers":{"Authorization":"FAKE1"}}}}"#,
    );
    write(
        root,
        ".agents/mcp_config.json",
        r#"{"mcpServers":{"local":{"command":"node","args":["FAKE2"],"env":{"TOKEN":"FAKE2","SAME":"FAKE"},"extra":"FAKE2"},"remote":{"serverUrl":"https://example.test/mcp?token=FAKE","headers":{"Authorization":"FAKE2"}}}}"#,
    );
    write(
        root,
        ".agents/mcp.json",
        r#"{"mcpServers":{"remote":{"url":"https://example.test/other?token=FAKE","type":"sse","headers":{"Authorization":"FAKE1"}}}}"#,
    );
    let page = super::read(root).unwrap();
    assert!(!page.to_string().contains("FAKE"));
    let first = &page["files"][0]["servers"];
    let second = &page["files"][2]["servers"];
    let third = &page["files"][3]["servers"];
    let compare = |left: &Value, right: &Value| {
        left["differences"][right["group"].as_u64().unwrap().to_string()].clone()
    };
    assert_eq!(
        compare(&first["local"], &second["local"]),
        json!(["args", "env.TOKEN", "other"])
    );
    assert_eq!(
        compare(&first["remote"], &second["remote"]),
        json!(["headers.Authorization"])
    );
    assert_eq!(
        compare(&first["remote"], &third["remote"]),
        json!(["transport", "url"])
    );
    assert_eq!(
        compare(&second["remote"], &first["remote"]),
        json!(["headers.Authorization"])
    );
}

#[cfg(unix)]
#[test]
fn read_only_second_file_leaves_first_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(root, CONFIG_FILE, "{}");
    write(root, ".codex/config.toml", "# original\n");
    let codex = root.join(".codex/config.toml");
    std::fs::set_permissions(&codex, std::fs::Permissions::from_mode(0o444)).unwrap();
    let make = |agent| {
        change(
            root,
            agent,
            json!({"demo":edit(json!({"command":"node"}))}),
            json!([]),
        )
    };
    let mut second = make("codex");
    second["allowShared"] = json!(true);
    let page = save_with_backup(
        root,
        &root.join("private"),
        &json!([make("claude"), second]),
    )
    .unwrap();
    assert_eq!(page["results"][0]["status"], "pending");
    assert_eq!(page["results"][1]["status"], "failed");
    assert_eq!(page["results"][1]["error"], "MCP file is read-only.");
    assert_eq!(
        std::fs::read_to_string(root.join(CONFIG_FILE)).unwrap(),
        "{}"
    );
    assert_eq!(std::fs::read_to_string(codex).unwrap(), "# original\n");
}
