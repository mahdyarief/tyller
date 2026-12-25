    use super::*;

    const CONFIG_FILE: &str = ".mcp.json";
    const BACKUP_FILE: &str = ".mcp.json.tyller-backup";

    fn view(root: &Path, agent: &str) -> Result<Value, String> {
        let files = super::read(root)?["files"].take();
        let file = files.as_array().unwrap().iter().find(|f| f["agent"] == agent);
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

    fn save_as(root: &Path, agent: &str, revision: &str, servers: Value) -> Result<Value, String> {
        let remove: Vec<String> = match (view(root, agent), servers.as_object()) {
            (Ok(now), Some(next)) => now["servers"]
                .as_object()
                .unwrap()
                .keys()
                .filter(|name| !next.contains_key(*name))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let change = json!([{"agent": agent, "revision": revision, "set": servers, "remove": remove}]);
        save_with_backup(root, &root.join("private"), &change)?;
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
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&sample())).unwrap();
        dir
    }

    #[test]
    fn read_masks_secrets_and_keeps_public_fields() {
        let dir = seeded();
        let view = read(dir.path()).unwrap();
        assert_eq!(view["servers"]["local"]["env"]["API_KEY"], json!(MASK));
        assert_eq!(view["servers"]["local"]["env"]["DEBUG"], json!(MASK));
        assert_eq!(view["servers"]["local"]["command"], json!("npx"));
        assert_eq!(view["servers"]["local"]["disabled"], json!(false));
        assert_eq!(
            view["servers"]["remote"]["headers"]["Authorization"],
            json!(MASK)
        );
        assert_eq!(
            view["servers"]["remote"]["url"],
            json!("https://example.test/mcp")
        );
        assert_eq!(view["revision"].as_str().unwrap().len(), 64);
        assert!(view.get("foreignTop").is_none());
    }

    #[test]
    fn save_preserves_masked_secrets_foreign_keys_and_backup() {
        let dir = seeded();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["local"]["env"]["DEBUG"] = json!("2");
        servers.as_object_mut().unwrap().remove("remote");
        servers["added"] = json!({
            "command": "node",
            "env": {"NEW": "value"},
            "custom": 1
        });
        let saved = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        assert_ne!(saved["revision"], view["revision"]);
        assert_eq!(saved["servers"]["local"]["env"]["API_KEY"], json!(MASK));
        assert_eq!(saved["servers"]["local"]["env"]["DEBUG"], json!(MASK));
        assert!(saved["servers"].get("remote").is_none());
        assert_eq!(saved["servers"]["added"]["env"]["NEW"], json!(MASK));

        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["foreignTop"], json!({"keep": true}));
        assert_eq!(raw["mcpServers"]["local"]["disabled"], json!(false));
        assert_eq!(
            raw["mcpServers"]["local"]["env"]["API_KEY"],
            json!("sk-real")
        );
        assert_eq!(raw["mcpServers"]["local"]["env"]["DEBUG"], json!("2"));
        assert!(raw["mcpServers"].get("remote").is_none());
        assert_eq!(raw["mcpServers"]["added"]["env"]["NEW"], json!("value"));
        assert_eq!(raw["mcpServers"]["added"]["custom"], json!(1));

        assert!(!dir.path().join(BACKUP_FILE).exists());
        let backup = std::fs::read_to_string(dir.path().join("private").join(BACKUP_FILE)).unwrap();
        assert_eq!(backup, pretty(&sample()));
    }

    #[test]
    fn save_rejects_stale_revision() {
        let dir = seeded();
        let before = std::fs::read(dir.path().join(CONFIG_FILE)).unwrap();
        let err = save(dir.path(), "not-the-revision", json!({})).unwrap_err();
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
        let rev = revision_of(&std::fs::read(&target).unwrap());
        assert!(save(dir.path(), &rev, json!({}))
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
            &revision_of(&[]),
            json!({"s": {"command": "node", "args": ["a".repeat(MAX_BYTES)]}}),
        )
        .unwrap_err();
        assert!(err.contains("byte limit"), "{err}");
        assert!(!fresh.path().join(CONFIG_FILE).exists());
    }

    #[test]
    fn rejects_masked_placeholder_without_stored_secret() {
        let dir = tempfile::tempdir().unwrap();
        let err = save(
            dir.path(),
            &revision_of(&[]),
            json!({"s": {"command": "node", "env": {"K": MASK}}}),
        )
        .unwrap_err();
        assert!(err.contains("masked"), "{err}");
        assert!(!dir.path().join(CONFIG_FILE).exists());

        let seeded_dir = seeded();
        let view = read(seeded_dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["remote"]["headers"]["X-New"] = json!(MASK);
        assert!(save(
            seeded_dir.path(),
            view["revision"].as_str().unwrap(),
            servers
        )
        .is_err());
    }

    #[test]
    fn save_restores_masked_values_at_every_depth() {
        let doc = json!({
            "mcpServers": {
                "deep": {
                    "command": "node",
                    "credentials": {"user": "real-user", "password": "real-pass"},
                    "tokens": ["tok-1", "tok-2"],
                    "items": [
                        {"name": "one", "apiKey": "sk-item-1"},
                        {"name": "two", "apiKey": "sk-item-2"}
                    ]
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let view = read(dir.path()).unwrap();
        assert_eq!(
            view["servers"]["deep"]["credentials"]["user"],
            json!(MASK)
        );
        assert_eq!(view["servers"]["deep"]["tokens"][0], json!(MASK));
        assert_eq!(
            view["servers"]["deep"]["items"][0]["apiKey"],
            json!(MASK)
        );
        let mut servers = view["servers"].clone();
        servers["deep"]["command"] = json!("deno");
        let saved = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        assert_eq!(saved["servers"]["deep"]["credentials"]["user"], json!(MASK));
        assert_eq!(saved["servers"]["deep"]["items"][0]["apiKey"], json!(MASK));
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["mcpServers"]["deep"]["command"], json!("deno"));
        assert_eq!(
            raw["mcpServers"]["deep"]["credentials"]["user"],
            json!("real-user")
        );
        assert_eq!(
            raw["mcpServers"]["deep"]["credentials"]["password"],
            json!("real-pass")
        );
        assert_eq!(
            raw["mcpServers"]["deep"]["tokens"],
            json!(["tok-1", "tok-2"])
        );
        assert_eq!(
            raw["mcpServers"]["deep"]["items"][0]["apiKey"],
            json!("sk-item-1")
        );
        assert_eq!(
            raw["mcpServers"]["deep"]["items"][1]["apiKey"],
            json!("sk-item-2")
        );
    }

    #[test]
    fn save_removes_absent_keys_from_server_but_keeps_top_level() {
        let dir = seeded();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["local"].as_object_mut().unwrap().remove("env");
        servers["local"].as_object_mut().unwrap().remove("args");
        servers["remote"].as_object_mut().unwrap().remove("url");
        let saved = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        assert!(saved["servers"]["local"].get("env").is_none());
        assert!(saved["servers"]["local"].get("args").is_none());
        assert!(saved["servers"]["remote"].get("url").is_none());
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["foreignTop"], json!({"keep": true}));
        assert!(raw["mcpServers"]["local"].get("env").is_none());
        assert!(raw["mcpServers"]["local"].get("args").is_none());
        assert!(raw["mcpServers"]["remote"].get("url").is_none());
        assert_eq!(
            raw["mcpServers"]["remote"]["headers"]["Authorization"],
            json!("Bearer real")
        );
    }

    #[test]
    fn save_refuses_exchanged_server_addresses_with_masked_secrets() {
        let doc = json!({
            "mcpServers": {
                "a": {
                    "type": "http",
                    "url": "https://a.example.test/mcp",
                    "headers": {"Authorization": "Bearer real-a"}
                },
                "b": {
                    "type": "http",
                    "url": "https://b.example.test/mcp",
                    "headers": {"Authorization": "Bearer real-b"}
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let before = std::fs::read(dir.path().join(CONFIG_FILE)).unwrap();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        let a = servers["a"].clone();
        let b = servers["b"].clone();
        servers["a"] = b;
        servers["b"] = a;
        let err = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap_err();
        assert!(
            err.contains("server a now has another server's address; enter its secrets again"),
            "{err}"
        );
        assert_eq!(std::fs::read(dir.path().join(CONFIG_FILE)).unwrap(), before);

        let mut servers = view["servers"].clone();
        servers["a"]["url"] = json!("https://new.example.test/mcp");
        save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(
            raw["mcpServers"]["a"]["url"],
            json!("https://new.example.test/mcp")
        );
        assert_eq!(
            raw["mcpServers"]["a"]["headers"]["Authorization"],
            json!("Bearer real-a")
        );
    }

    #[test]
    fn save_allows_command_change_to_shared_command_with_different_args() {
        let doc = json!({
            "mcpServers": {
                "a": {
                    "command": "uvx",
                    "args": ["server-a"],
                    "env": {"API_KEY": "sk-real-a"}
                },
                "b": {
                    "command": "npx",
                    "args": ["server-b"],
                    "env": {"API_KEY": "sk-real-b"}
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["a"]["command"] = json!("npx");
        save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap();
        let raw: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.path().join(CONFIG_FILE)).unwrap())
                .unwrap();
        assert_eq!(raw["mcpServers"]["a"]["command"], json!("npx"));
        assert_eq!(raw["mcpServers"]["a"]["args"], json!(["server-a"]));
        assert_eq!(
            raw["mcpServers"]["a"]["env"]["API_KEY"],
            json!("sk-real-a")
        );
        assert_eq!(
            raw["mcpServers"]["b"]["env"]["API_KEY"],
            json!("sk-real-b")
        );
    }

    #[test]
    fn save_refuses_exchanged_command_and_args_with_masked_secrets() {
        let doc = json!({
            "mcpServers": {
                "a": {
                    "command": "npx",
                    "args": ["server-a"],
                    "env": {"API_KEY": "sk-real-a"}
                },
                "b": {
                    "command": "npx",
                    "args": ["server-b"],
                    "env": {"API_KEY": "sk-real-b"}
                }
            }
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let before = std::fs::read(dir.path().join(CONFIG_FILE)).unwrap();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        let a = servers["a"].clone();
        let b = servers["b"].clone();
        servers["a"] = b;
        servers["b"] = a;
        let err = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap_err();
        assert!(
            err.contains("server a now has another server's address; enter its secrets again"),
            "{err}"
        );
        assert_eq!(std::fs::read(dir.path().join(CONFIG_FILE)).unwrap(), before);
    }

    #[test]
    fn rejects_masked_item_when_list_length_changes_or_nested_secret_missing() {
        let doc = json!({
            "mcpServers": {"s": {"command": "node", "tokens": ["tok-real"]}}
        });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE), pretty(&doc)).unwrap();
        let view = read(dir.path()).unwrap();
        let mut servers = view["servers"].clone();
        servers["s"]["tokens"] = json!([MASK, "tok-new"]);
        let err = save(dir.path(), view["revision"].as_str().unwrap(), servers).unwrap_err();
        assert!(err.contains("is masked but has no stored value"), "{err}");

        let err = save(
            dir.path(),
            view["revision"].as_str().unwrap(),
            json!({"s": {"command": "node", "tokens": ["tok-real"], "credentials": {"user": MASK}}}),
        )
        .unwrap_err();
        assert!(err.contains("is masked but has no stored value"), "{err}");
    }

    #[test]
    fn missing_file_reads_empty_and_first_save_creates_it() {
        let dir = tempfile::tempdir().unwrap();
        let view = read(dir.path()).unwrap();
        assert_eq!(view["servers"], json!({}));
        assert_eq!(view["revision"], json!(revision_of(&[])));
        let saved = save(
            dir.path(),
            view["revision"].as_str().unwrap(),
            json!({"s": {"command": "node", "args": ["a"]}}),
        )
        .unwrap();
        assert_eq!(saved["servers"]["s"]["args"], json!(["a"]));
        assert!(dir.path().join(CONFIG_FILE).exists());
        assert!(!dir.path().join(BACKUP_FILE).exists());
        assert_eq!(read(dir.path()).unwrap(), saved);
    }

    #[test]
    fn unchanged_save_does_not_rewrite_or_back_up() {
        let dir = seeded();
        let view = read(dir.path()).unwrap();
        let saved = save(
            dir.path(),
            view["revision"].as_str().unwrap(),
            view["servers"].clone(),
        )
        .unwrap();
        assert_eq!(saved, view);
        assert!(!dir.path().join(BACKUP_FILE).exists());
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
        std::fs::write(path, text).unwrap();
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
            assert_eq!(old["env"], json!({"KEY": MASK}), "{}", f.agent);
            assert!(old.get("type").is_none(), "{}", f.agent);

            // Saving what is shown changes nothing.
            let revision = shown["revision"].as_str().unwrap();
            save_as(root, f.agent, revision, shown["servers"].clone()).unwrap();
            assert_eq!(text(), f.text, "{}", f.agent);

            let mut servers = shown["servers"].clone();
            servers["old"]["command"] = json!("deno");
            servers["new"] = json!({"command": "npx", "args": ["-y", "tool"]});
            let saved = save_as(root, f.agent, revision, servers.clone()).unwrap();
            assert_eq!(text(), f.edited, "{}", f.agent);
            assert_eq!(saved["servers"], servers, "{}", f.agent);
            let backup = format!("private/{}.tyller-backup", f.file.replace('/', "_"));
            assert_eq!(std::fs::read_to_string(root.join(backup)).unwrap(), f.text);

            assert!(save_as(root, f.agent, revision, json!({}))
                .unwrap_err()
                .contains("stale"));

            write(root, f.file, f.text);
            let mut servers = shown["servers"].clone();
            servers.as_object_mut().unwrap().remove("old");
            save_as(root, f.agent, revision, servers).unwrap();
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
            .map(|agent| json!({"agent": agent, "revision": revision_of(&[]), "set": {"docs": entry}}))
            .collect();
        save_with_backup(root, &root.join("private"), &json!(changes)).unwrap();
        for agent in agents {
            let shown = view(root, agent).unwrap();
            assert_eq!(
                shown["servers"]["docs"],
                json!({"url": "https://docs.test/mcp", "headers": {"X-Key": MASK}}),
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
            json!({"agent": agent, "revision": revision_of(&[]), "set": {name: entry}})
        };
        let good = set("claude", "docs", json!({"command": "npx"}));
        for bad in [
            set("freebuff", "docs", json!({"url": "https://docs.test/mcp"})),
            set("codex", "a.b", json!({"command": "npx"})),
            set("codex", "docs", json!({"command": "npx", "env": {"K": MASK}})),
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
            let bad = others.as_array().unwrap().iter().filter(|f| f.get("error").is_some());
            assert_eq!(bad.count(), 1);
            let revision = revision_of(b"key = \"sk-real\" oops");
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
            let revision = revision_of(f.text.as_bytes());
            let error = save_as(dir.path(), f.agent, &revision, entry()).unwrap_err();
            assert!(error.contains("symlink"), "{error}");
            assert_eq!(std::fs::read_to_string(&target).unwrap(), f.text);
        }
        for (agent, folder) in [("codex", ".codex"), ("freebuff", ".agents")] {
            let dir = tempfile::tempdir().unwrap();
            let outside = tempfile::tempdir().unwrap();
            symlink(outside.path(), dir.path().join(folder)).unwrap();
            let error = save_as(dir.path(), agent, &revision_of(&[]), entry()).unwrap_err();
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
        doc.set(&["mcp_servers", "b"], &json!({"command": "y"})).unwrap();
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
            "{\"k\": 1, \"k\": {\"n\": 2}}",
        ] {
            let mut doc = Doc::json(text, true).unwrap();
            let before = doc.value().unwrap();
            doc.set(&["k", "n"], &json!({"deep": ["x"]})).unwrap();
            assert_eq!(doc.value().unwrap()["k"]["n"], json!({"deep": ["x"]}), "{text}");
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
