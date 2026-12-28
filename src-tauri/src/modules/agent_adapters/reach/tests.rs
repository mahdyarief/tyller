use super::*;
use tyller_control_protocol::public::agents::AGENT_OPS;

fn agent(program: &str, args: &[&str]) -> ResolvedAgent {
    ResolvedAgent {
        permission: tyller_state::settings::AgentPermission::Full,
        command: String::new(),
        program: program.into(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        env: vec![],
        brief: AgentBrief::Argument,
        model_flag: Some("--model".into()),
    }
}

#[test]
fn codex_and_claude_put_their_arguments_right_after_the_program() {
    let codex = tools(
        "codex",
        &agent("/opt/x/codex", &["--yolo"]),
        Some("/opt/tyller-cli"),
    )
    .unwrap();
    assert_eq!(codex[0], "-c");
    assert_eq!(
        codex[1],
        "mcp_servers.tyller_pane={command=\"/opt/tyller-cli\",args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}"
    );
    let claude = tools("claude", &agent("claude", &[]), Some("/opt/tyller-cli")).unwrap();
    assert_eq!(
        claude[0],
        "--mcp-config={\"mcpServers\":{\"tyller_pane\":{\"command\":\"/opt/tyller-cli\",\"args\":[\"mcp\"]}}}"
    );
    let allowed = claude[1].strip_prefix("--allowedTools=").unwrap();
    assert_eq!(allowed, claude_tools().join(","));
    assert!(allowed.starts_with("mcp__tyller_pane__agent_list,"));
    assert!(allowed.contains(",mcp__tyller_pane__list_terminals"));
    assert!(!allowed.contains("agent_stop"));
}

#[test]
fn a_path_with_a_space_a_quote_and_a_backslash_round_trips() {
    let cli = r#"/tmp/tyller dir/tyller "cli" \ bin/tyller-cli"#;
    let codex = tools("codex", &agent("codex", &[]), Some(cli)).unwrap();
    let quoted = codex[1]
        .strip_prefix("mcp_servers.tyller_pane={command=")
        .unwrap()
        .split_once(",args=")
        .unwrap()
        .0;
    assert_eq!(serde_json::from_str::<String>(quoted).unwrap(), cli);
    assert!(codex[1].ends_with(
        ",args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}"
    ));
    let claude = tools("claude", &agent("claude", &[]), Some(cli)).unwrap();
    let config = claude[0].strip_prefix("--mcp-config=").unwrap();
    let parsed: serde_json::Value = serde_json::from_str(config).unwrap();
    assert_eq!(parsed["mcpServers"]["tyller_pane"]["command"], cli);
    assert_eq!(
        parsed["mcpServers"]["tyller_pane"]["args"],
        serde_json::json!(["mcp"])
    );
}

#[test]
fn an_owner_server_or_a_remote_codex_session_gets_no_extra_arguments() {
    for (id, program, args) in [
        (
            "codex",
            "/opt/codex",
            &["-c", "mcp_servers.tyller_pane={command=\"/x\"}"][..],
        ),
        ("codex", "/opt/codex", &["--remote"][..]),
        ("codex", "/opt/codex", &["--cloud=yes"][..]),
        (
            "claude",
            "/opt/claude",
            &["--mcp-config={\"mcpServers\":{\"tyller_pane\":{}}}"][..],
        ),
    ] {
        assert_eq!(
            tools(id, &agent(program, args), Some("/cli")),
            None,
            "{id} {args:?}"
        );
    }
}

#[test]
fn only_codex_and_claude_form_argument_briefs_with_a_cli_get_tools() {
    let cli = Some("/cli");
    assert_eq!(
        tools("openclaude", &agent("/opt/openclaude", &["--yolo"]), cli),
        tools("claude", &agent("/opt/claude", &[]), cli)
    );
    for (id, program) in [
        ("agy", "/opt/agy"),
        ("antigravity", "/opt/agy"),
        ("freebuff", "/opt/freebuff"),
        ("commandcode", "/opt/commandcode"),
        ("openclaude", "/opt/claude"),
        ("claude", "/opt/openclaude"),
        ("mine", "/opt/claude"),
        ("claude", "/usr/bin/npx"),
        ("claude", "/opt/my-claude"),
        ("codex", "/opt/my-codex"),
        ("codex", "npx"),
        ("claude", "env"),
    ] {
        assert_eq!(tools(id, &agent(program, &[]), cli), None, "{id} {program}");
    }
    assert_eq!(tools("claude", &agent("/opt/claude", &[]), None), None);
    let mut manual = agent("claude", &[]);
    manual.brief = AgentBrief::Manual { auto: false };
    assert_eq!(tools("claude", &manual, cli), None);
    let mut flag = agent("codex", &[]);
    flag.brief = AgentBrief::Flag { flag: "-p".into() };
    assert_eq!(tools("codex", &flag, cli), None);
    assert!(tools("claude", &agent("/opt/x/claude", &["--verbose"]), cli).is_some());
    assert!(tools(
        "codex",
        &agent("/opt/x/codex", &["--yolo", "-c", "a=b"]),
        cli
    )
    .is_some());
}

#[test]
fn the_allowed_tools_are_the_agent_tools_without_stop_and_list_terminals() {
    let mut expected: Vec<&str> = AGENT_OPS
        .iter()
        .copied()
        .filter(|op| *op != "agent_stop")
        .collect();
    // The CLI already offers agent_wait; the server lists it beside
    // agent_list and agent_spawn.
    if !expected.contains(&"agent_wait") {
        expected.push("agent_wait");
    }
    expected.push("list_terminals");
    expected.sort();
    let mut allowed = ALLOWED.to_vec();
    allowed.sort();
    assert_eq!(allowed, expected);
    assert!(!ALLOWED.contains(&"agent_stop"));
    let names = claude_tools();
    assert_eq!(names.len(), ALLOWED.len());
    for (name, tool) in names.iter().zip(ALLOWED) {
        assert_eq!(name, &format!("mcp__{SERVER}__{tool}"));
    }
    let text = format!(
        "{} {}",
        fixed_start(Reach::Tools("/x")),
        report_line(Reach::Tools("/x"))
    );
    for tool in [
        "agent_spawn",
        "agent_wait",
        "agent_list",
        "task_create",
        "task_update",
        "task_complete",
        "list_terminals",
        "task_report",
        "task_inbox",
    ] {
        assert!(text.contains(tool), "{tool}");
        assert!(ALLOWED.contains(&tool), "{tool}");
    }
}

#[test]
fn the_line_of_a_pasted_task_is_replaced_like_any_other() {
    let mut brief = "do it".to_owned();
    set_report_line(
        &mut brief,
        &pasted_report_line(Reach::Cli(Some("/old/tyller-cli"))),
    );
    assert!(brief.contains("run: `\"/old/tyller-cli\" task report"));
    assert!(brief.contains("`task inbox`. Read them once before you start"));
    let new = pasted_report_line(Reach::Cli(Some("/new/tyller-cli")));
    set_report_line(&mut brief, &new);
    assert_eq!(brief, format!("do it\n\n{new}"));
}

#[test]
fn the_start_text_names_task_list_once_says_free_worker_first_and_stays_short() {
    let tools_text = fixed_start(Reach::Tools("/opt/tyller cli"));
    assert_eq!(tools_text.matches("task_list").count(), 1, "{tools_text}");
    assert!(
        tools_text.contains("agent_list, task_list, task_create"),
        "{tools_text}"
    );
    let cli_text = fixed_start(Reach::Cli(Some("/opt/tyller cli")));
    assert_eq!(cli_text.matches("task list").count(), 1, "{cli_text}");
    assert!(!cli_text.contains("task_list"), "{cli_text}");
    for (text, assign, spawn) in [
        (
            &tools_text,
            "with agent_assign",
            "agent_spawn only if none is free",
        ),
        (
            &cli_text,
            "agent assign --tab",
            "another only if none is free",
        ),
    ] {
        let first = text
            .find("first to a free worker of the wanted agent")
            .unwrap();
        assert!(
            text[first..].contains(assign) && text[first..].contains(spawn),
            "{text}"
        );
        assert!(
            text.chars().count() - TASK_RULES.len() <= 1240,
            "{}: {text}",
            text.chars().count() - TASK_RULES.len()
        );
    }
    // The first step after the plan must work while there is no worker yet.
    assert!(
        cli_text.find("agent spawn --tab") < cli_text.find("agent assign --tab"),
        "{cli_text}"
    );
}

#[test]
fn texts_name_the_matching_form_and_the_program_path() {
    let tools_reach = Reach::Tools("/opt/tyller cli");
    let cli_reach = Reach::Cli(Some("/opt/tyller cli"));
    let bare = Reach::Cli(None);
    let quoted = serde_json::to_string("/opt/tyller cli").unwrap();
    let tools_text = fixed_start(tools_reach);
    assert!(tools_text.contains("MCP server tyller_pane"));
    assert!(tools_text.contains(&format!("run the program {quoted} with agent spawn")));
    let cli_text = fixed_start(cli_reach);
    assert!(!cli_text.contains("MCP server"));
    for (text, program) in [(&cli_text, quoted.as_str()), (&fixed_start(bare), "tyller")] {
        assert!(
            text.contains(&format!("`{program} task create --title")),
            "{text}"
        );
        assert!(text.contains("`agent spawn --tab") && text.contains("`terminals`"));
    }
    let report_tools = report_line(tools_reach);
    assert!(report_tools.starts_with(REPORT_START));
    assert!(report_tools.contains("tool task_report"));
    assert!(report_tools.contains(&format!("run the program {quoted} with task report")));
    let report_cli = report_line(cli_reach);
    assert!(report_cli.starts_with(REPORT_START));
    assert!(report_cli.contains(&format!("run: `{quoted} task report --message")));
    assert!(report_cli.contains("Read messages: the same program with `task inbox`."));
    assert_eq!(
        report_line(bare),
        "When you finish, or need an answer, run: `tyller task report --message \"<short result>\" [--artifact <file>] [--state done|question|failed]`; <file> must be in the workspace folder; only done moves the task on. For questions add --recipient coordinator, or --recipient person for human decisions. Chat renders Markdown. Keep reports short with headings and lists. Read messages: the same program with `task inbox`."
    );
    for line in [report_line(tools_reach), report_line(cli_reach)] {
        assert!(line.contains("state done|question|failed"), "{line}");
    }
    for text in [fixed_start(tools_reach), fixed_start(cli_reach)] {
        assert!(
            text.contains("task_create") || text.contains("task create"),
            "{text}"
        );
        assert!(
            text.contains("task_update") || text.contains("task update"),
            "{text}"
        );
        assert!(text.contains("needs_you"), "{text}");
        assert!(text.contains(START_RULES), "{text}");
        assert!(
            text.contains("do not end your turn before every worker has reported"),
            "{text}"
        );
        assert!(
            text.contains("agent_spawn") || text.contains("agent spawn"),
            "{text}"
        );
        assert!(text.contains("task") && text.contains("note"), "{text}");
    }
}

#[test]
fn a_text_names_the_path_once_and_before_its_first_command() {
    let path = "/opt/tyller cli";
    let mut texts = vec![];
    for reach in [Reach::Tools(path), Reach::Cli(Some(path))] {
        texts.extend([
            fixed_start(reach),
            report_line(reach),
            pasted_report_line(reach),
        ]);
    }
    for text in texts {
        assert_eq!(text.matches(path).count(), 1, "{text}");
        assert!(
            !text.contains("`tyller"),
            "no word stands for the program: {text}"
        );
    }
}

#[test]
fn an_old_report_line_without_done_is_still_replaced() {
    let old_cli = "When you finish, or need an answer, run: terax task report --message \"<short result>\" [--artifact <file>] [--state question|failed]. Read messages with: terax task inbox.";
    let old_tools = "When you finish, or need an answer, use the tool task_report with message \"<short result>\" (optional artifact and state question|failed), and task_inbox.";
    let new = report_line(Reach::Cli(Some("/opt/tyller-cli")));
    let last_cli = "When you finish, or need an answer, run: terax task report --message \"<short result>\" [--artifact <file>] [--state done|question|failed]; only done moves the task on. Read messages with: terax task inbox.";
    let last_tools = "When you finish, or need an answer, use the tool task_report with message \"<short result>\" (optional artifact and state done|question|failed; only done moves the task on), and task_inbox. If you do not have them, run the program tyller with task report --message \"<short result>\" [--artifact <file>] [--state done|question|failed], and task inbox.";
    let long_cli = "When you finish, or need an answer, run: \"/old/tyller cli\" task report --message \"<short result>\" [--artifact <file>] [--state done|question|failed]; <file> must be in the workspace folder; only done moves the task on. Read messages with: \"/old/tyller cli\" task inbox.";
    let named_cli = "When you finish, or need an answer, run (`terax` means \"/old/terax cli\"): `terax task report --message \"<short result>\" [--artifact <file>] [--state done|question|failed]`; <file> must be in the workspace folder; only done moves the task on. Read messages with `terax task inbox`.";
    let bare = report_line(Reach::Cli(None));
    for old in [
        named_cli, old_cli, old_tools, last_cli, last_tools, long_cli, &bare,
    ] {
        let mut brief = format!("do the work\n\n{old}");
        set_report_line(&mut brief, &new);
        assert_eq!(brief.matches(REPORT_START).count(), 1, "{brief}");
        assert!(brief.contains(&new), "{brief}");
        assert!(!brief.contains(old), "{brief}");
        assert!(brief.starts_with("do the work\n\n"));
    }
}

#[test]
fn a_report_line_is_replaced_once_by_its_fixed_beginning() {
    let old = report_line(Reach::Cli(Some("/old/tyller-cli")));
    let new = report_line(Reach::Tools("/new/tyller-cli"));
    let mut brief = format!("do the work\n\n{old}");
    set_report_line(&mut brief, &new);
    assert_eq!(brief.matches(REPORT_START).count(), 1);
    assert!(brief.contains(&new));
    assert!(!brief.contains("/old/tyller-cli"));
    assert!(brief.starts_with("do the work\n\n"));
    let mut fresh = "do the work".to_owned();
    set_report_line(&mut fresh, &new);
    assert_eq!(fresh, format!("do the work\n\n{new}"));
}

#[test]
fn a_persons_own_sentence_mentioning_the_marker_stays_and_only_our_line_is_replaced() {
    let new = report_line(Reach::Tools("/new/tyller-cli"));
    let old = report_line(Reach::Cli(None));
    let brief_text = format!(
        "The brief says \"When you finish, or need an answer,\" in a sentence.\n\
         When you finish, or need an answer, tell me in your own words.\n\
         {old}\n\n{old}"
    );
    let mut brief = brief_text.clone();
    set_report_line(&mut brief, &new);
    assert!(brief.contains("The brief says \"When you finish, or need an answer,\" in a sentence."));
    assert!(brief.contains("When you finish, or need an answer, tell me in your own words."));
    assert_eq!(brief.matches(REPORT_START).count(), 3);
    assert_eq!(brief.matches(&new).count(), 1);
    assert!(!brief.contains("tyller task report"));
    assert!(brief.contains(&new));
}

/// The chat prompts assert the same constant, so the two cannot drift apart.
#[test]
fn both_terminal_forms_carry_the_shared_rules_once() {
    for reach in [Reach::Tools("/x"), Reach::Cli(None)] {
        let text = fixed_start(reach);
        assert_eq!(text.matches(TASK_RULES).count(), 1, "{text}");
        assert!(!text.contains("Plan first") && !text.contains("First plan"));
    }
    for (case, rule) in [
        (
            "a bug",
            "Repo, code and long work goes to a terminal worker",
        ),
        ("a small direct edit", "still record that task and close it"),
        ("a question", "lookups directly, without a task"),
        ("a follow-up", "follow-ups reuse it"),
        ("a report", "name the best next step"),
        ("no new work", "never start unrequested work"),
        ("no filler", "Skip this after a plain question"),
    ] {
        assert!(TASK_RULES.contains(rule), "{case}");
    }
}
