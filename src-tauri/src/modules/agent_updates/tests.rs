use super::*;

#[test]
fn verified_sources_only() {
    let agents = builtin_agents();
    for (id, package) in [
        ("claude", "@anthropic-ai/claude-code"),
        ("codex", "@openai/codex"),
        ("pi", "@earendil-works/pi-coding-agent"),
        ("opencode", "@opencode/cli"),
        ("freebuff", "freebuff"),
        ("openclaude", "@rayss-dev/openclaude"),
        ("commandcode", "command-code"),
        ("kilo", "@kilocode/cli"),
    ] {
        let agent = agents.iter().find(|a| a.id == id).unwrap();
        let path = Path::new("/lib/node_modules").join(package).join("bin/cli");
        assert_eq!(
            source(agent, &path),
            Some((
                format!("https://registry.npmjs.org/{package}/latest"),
                format!("npm install -g {package}@latest")
            ))
        );
    }
    for a in &agents {
        assert!(source(a, Path::new("/local/build/cli")).is_none());
        match a.id.as_str() {
            "claude" => assert_eq!(
                source(a, Path::new("/share/claude/versions/1.0.0"))
                    .unwrap()
                    .1,
                "claude update"
            ),
            "antigravity" => assert_eq!(a.native_update().unwrap().1, "agy update"),
            "grok" => {
                for (name, feed) in [
                    ("grok-linux-x64", "stable"),
                    ("agent-host-1.2.3-linux-x64", "unified/latest"),
                ] {
                    let path = Path::new("/home/example/.grok/downloads").join(name);
                    assert_eq!(
                        source(a, &path),
                        Some((format!("https://x.ai/cli/{feed}"), "grok update".into()))
                    );
                }
            }
            _ => assert!(a.update_package().is_some()),
        }
    }
}

#[test]
fn daily_opt_out_and_disabled_agents() {
    let mut s = Settings::default();
    let agent = builtin_agents().remove(0);
    assert!(eligible(&s, &agent, true));
    s.cli_agents
        .stored
        .get_or_insert_default()
        .disable_daily_checks = true;
    assert!(!eligible(&s, &agent, true));
    assert!(eligible(&s, &agent, false));
    s.cli_agents
        .stored
        .as_mut()
        .unwrap()
        .overrides
        .entry(agent.id.clone())
        .or_default()
        .enabled = Some(false);
    assert!(!eligible(&s, &agent, false));
}

#[tokio::test]
async fn offline_silent_and_one_request() {
    let mut calls = 0;
    let feed = Some(("fake".into(), "fixed".into()));
    for (latest, expected) in [
        (None, None),
        (Some("1.0.0"), None),
        (Some("v1.0.1"), Some("fixed")),
    ] {
        let result = compare("1.0.0".into(), feed.clone(), async |_| {
            calls += 1;
            latest.map(String::from)
        })
        .await;
        assert_eq!(result.installed, "1.0.0");
        assert_eq!(result.command.as_deref(), expected);
    }
    assert_eq!(calls, 3);
}

#[cfg(unix)]
#[test]
fn timeout() {
    let start = Instant::now();
    assert_eq!(
        probe(Command::new("sleep").arg("5"), Duration::from_millis(50)),
        None
    );
    assert!(start.elapsed() < Duration::from_secs(2));
}

#[test]
fn daily_cache_expires_at_24_hours() {
    let hit = Check {
        at: Instant::now(),
        result: None,
    };
    assert!(hit.fresh(hit.at + DAY - Duration::from_secs(1), DAY));
    assert!(!hit.fresh(hit.at + DAY, DAY));
    assert!(!hit.fresh(hit.at + PAGE, PAGE));
}
