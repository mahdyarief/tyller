//! How an agent started by Tyller reaches this Tyller: launch arguments and
//! the texts that name the tools or the bundled CLI.

use std::path::Path;

use tyller_state::settings::AgentBrief;

use crate::modules::agent_command::ResolvedAgent;

/// The MCP server every started Codex, Claude and OpenClaude points at Tyller.
pub const SERVER: &str = "tyller_pane";

/// The tools of that server an agent may call without a question, plus the
/// Space's own `list_terminals`. `agent_stop` stays out: it asks first, and a
/// person can keep the answer for the session.
pub const ALLOWED: &[&str] = &[
    "agent_list",
    "agent_status",
    "agent_spawn",
    "agent_assign",
    "agent_wait",
    "task_create",
    "task_update",
    "task_list",
    "task_send",
    "task_artifact",
    "task_inbox",
    "task_report",
    "task_complete",
    "list_terminals",
];

/// Start texts and report lines for one way of reaching Tyller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reach<'a> {
    /// The MCP server by launch arguments, with the CLI path as fallback.
    Tools(&'a str),
    /// The CLI by exact path, or bare `tyller` when no bundled CLI exists.
    Cli(Option<&'a str>),
}

impl<'a> Reach<'a> {
    pub fn for_launch(tools: bool, cli: Option<&'a str>) -> Self {
        match (tools, cli) {
            (true, Some(cli)) => Self::Tools(cli),
            _ => Self::Cli(cli),
        }
    }

    fn program(&self) -> String {
        let path = match self {
            Self::Tools(cli) => Some(*cli),
            Self::Cli(cli) => *cli,
        };
        program(path)
    }
}

/// The program a text names: the exact CLI path quoted as a JSON string, or
/// bare `tyller` only when no bundled CLI exists.
pub fn program(cli: Option<&str>) -> String {
    match cli {
        Some(path) => serde_json::to_string(path).unwrap_or_else(|_| "tyller".to_owned()),
        None => "tyller".to_owned(),
    }
}

/// The launch arguments that make `agent` reach Tyller through the MCP server,
/// directly after the program. `None` for anything that gets no arguments.
pub fn tools(id: &str, agent: &ResolvedAgent, cli: Option<&str>) -> Option<Vec<String>> {
    let cli = cli?;
    if agent.brief != AgentBrief::Argument || owns_server(&agent.args) {
        return None;
    }
    let stem = Path::new(&agent.program).file_stem()?.to_str()?;
    let quoted = serde_json::to_string(cli).ok()?;
    match id {
        "codex" if stem == "codex" && !has_flag(&agent.args, "--remote")
            && !has_flag(&agent.args, "--cloud") => Some(codex_args(&quoted)),
        "claude" | "openclaude" if stem == id => Some(claude_args(&quoted)),
        _ => None,
    }
}

fn codex_args(cli: &str) -> Vec<String> {
    vec![
        "-c".to_owned(),
        format!(
            "mcp_servers.{SERVER}={{command={cli},args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}}"
        ),
    ]
}

fn claude_args(cli: &str) -> Vec<String> {
    vec![
        format!(
            "--mcp-config={{\"mcpServers\":{{\"{SERVER}\":{{\"command\":{cli},\"args\":[\"mcp\"]}}}}}}"
        ),
        format!("--allowedTools={}", claude_tools().join(",")),
    ]
}

/// The exact tool names Claude may call without a question.
pub fn claude_tools() -> Vec<String> {
    ALLOWED
        .iter()
        .map(|tool| format!("mcp__{SERVER}__{tool}"))
        .collect()
}

fn owns_server(args: &[String]) -> bool {
    args.iter().any(|arg| {
        // A person's own arguments from before the rename still count.
        ["tyller_pane", "terax_pane"].iter().any(|name| {
            arg.contains(&format!("mcp_servers.{name}")) || arg.contains(&format!("\"{name}\""))
        })
    })
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter()
        .any(|arg| arg == flag || arg.starts_with(&format!("{flag}=")))
}

/// The fixed beginning of the report line, also the key a follow-up brief is
/// rewritten by.
pub const REPORT_START: &str = "When you finish, or need an answer,";

/// What a slow model did instead: it looked at every tab first, and never asked
/// for the task.
const START_RULES: &str = "If the person names the agent, do not look around first. If they give no \
    task for the worker, ask one question; never invent one.";

pub fn fixed_start(reach: Reach<'_>) -> String {
    let program = reach.program();
    match reach {
        Reach::Tools(_) => format!(
            "You coordinate CLI workers in this Tyller Space. {START_RULES} Use the MCP server {SERVER}: \
             agent_assign, agent_spawn, agent_wait, agent_list, task_list, task_create, \
             task_update, task_complete, and list_terminals (other open tabs). Give new work \
             first to a free worker of the wanted agent with agent_assign; agent_spawn only if none is \
             free, parts must run at the same time, it needs a clean start, or the person asks for a \
             new worker. Keep calling \
             agent_wait with its last cursor; do not end your turn before every worker has reported. \
             First plan with task_create (one per part, small jobs one); pass its number as task to \
             agent_assign or agent_spawn; update status with task_update; use needs_you and a note if the person must \
             answer. Without them, run the program {program} with agent spawn --tab <name> \
             --title \"<title>\" --provider <agent> --brief \"<text>\" --request-id <id> --task <n>, \
             agent assign --tab <name> --brief \"<text>\" --request-id <id>, agent wait, agent list, task create --title \"<title>\" --request-id <id>, task update \
             --task <n> --revision <r>, task complete, and terminals."
        ),
        Reach::Cli(_) => format!(
            "You coordinate CLI workers in this Tyller Space. Step 1 shows a whole command; the \
             other commands are for the same program. Options in [ ] are \
             optional; <id> is a new id you choose.\n{START_RULES}\n\
             1. Plan first: `{program} task create --title \"<title>\" --request-id <id>`, one per \
             part; a small job is one task. Its number is <n> below.\n\
             2. No worker yet: propose one: `agent spawn --tab <name> \
             --provider <agent> --brief \"<text>\" --request-id <id> [--title \"<title>\"] \
             [--task <n>]`, one call each; a person approves.\n\
             3. Later work goes first to a free worker of the wanted agent: `agent \
             assign --tab <name> --brief \"<text>\" --request-id <id> [--task <n>]`. Propose \
             another only if none is free, parts must run at the same time, it needs a clean \
             start, or the person asks for one.\n\
             4. Run `agent wait` with the last cursor; do not end your turn before every \
             worker has reported.\n\
             5. Read results with `agent list`, tasks with `task list`, other tabs \
             with `terminals`. Update status with `task update --task <n> --revision \
             <r>`; use `needs_you` and a note if the person must answer. Close with `task \
             complete`."
        ),
    }
}

pub fn report_line(reach: Reach<'_>) -> String {
    let program = reach.program();
    match reach {
        Reach::Tools(_) => format!(
            "{REPORT_START} use the tool task_report with message \"<short result>\" (optional \
             artifact, a file in the workspace folder, and state done|question|failed; only done \
             moves the task on), and task_inbox. \
             Without them, run the program {program} with task report --message \
             \"<short result>\" [--artifact <file>] [--state <state>], and task inbox."
        ),
        // The whole command: a model that read a stand-in word ran that word.
        Reach::Cli(_) => format!(
            "{REPORT_START} run: `{program} task report --message \"<short result>\" [--artifact \
             <file>] [--state done|question|failed]`; <file> must be in the workspace folder; only \
             done moves the task on. Read messages: the same program with `task inbox`."
        ),
    }
}

/// For a task a person pastes: the first call shows Tyller that it arrived.
pub fn pasted_report_line(reach: Reach<'_>) -> String {
    format!(
        "{} Read them once before you start, so Tyller sees that you have the task.",
        report_line(reach)
    )
}

/// Whether a whole line is the report line this module appends, or one an
/// earlier version did: with the path in each command, with a stand-in word
/// for it, or a bare `tyller`.
fn own_report_line(line: &str) -> bool {
    let Some(rest) = line.strip_prefix(REPORT_START) else {
        return false;
    };
    if rest.starts_with(" use the tool task_report with message ") {
        return true;
    }
    let named = ["tyller", "terax"].iter().find_map(|word| {
        rest.strip_prefix(&format!(" run (`{word}` means "))
            .map(|after| after.split_once(&format!("): `{word} task report --message ")))
    });
    let parts = match named {
        Some(parts) => parts,
        None => rest
            .strip_prefix(" run: ")
            .and_then(|after| after.split_once(" task report --message ")),
    };
    let Some((program, tail)) = parts else {
        return false;
    };
    let program = program.strip_prefix('`').unwrap_or(program);
    let known_program = program == "tyller"
        || program == "terax"
        || (program.starts_with('"')
            && program.ends_with('"')
            && serde_json::from_str::<String>(program).is_ok());
    known_program
        && tail.contains("[--artifact <file>]")
        && (tail.contains("task inbox.") || tail.contains("task inbox`."))
}

/// Appends the report line, or replaces lines that really are ours from an
/// earlier launch (which may name an old CLI path). A person's own words that
/// happen to contain the fixed beginning are left alone.
pub fn set_report_line(brief: &mut String, line: &str) {
    let bytes = brief.as_bytes();
    let mut own: Vec<(usize, usize)> = Vec::new();
    let mut at = 0;
    loop {
        let end = brief[at..].find('\n').map_or(brief.len(), |n| at + n);
        let content_end = if end > at && bytes[end - 1] == b'\r' { end - 1 } else { end };
        if own_report_line(&brief[at..content_end]) {
            own.push((at, content_end));
        }
        if end == brief.len() {
            break;
        }
        at = end + 1;
    }
    if own.is_empty() {
        brief.push_str("\n\n");
        brief.push_str(line);
        return;
    }
    for &(start, end) in own[1..].iter().rev() {
        let mut del_end = end;
        if del_end < brief.len() && brief.as_bytes()[del_end] == b'\r' {
            del_end += 1;
        }
        if del_end < brief.len() && brief.as_bytes()[del_end] == b'\n' {
            del_end += 1;
        }
        brief.replace_range(start..del_end, "");
    }
    let (start, end) = own[0];
    brief.replace_range(start..end, line);
}

#[cfg(test)]
mod tests {
    use super::*;
    use tyller_control_protocol::public::agents::AGENT_OPS;

    fn agent(program: &str, args: &[&str]) -> ResolvedAgent {
        ResolvedAgent {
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
        let codex = tools("codex", &agent("/opt/x/codex", &["--yolo"]), Some("/opt/tyller-cli"))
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
        assert_eq!(parsed["mcpServers"]["tyller_pane"]["args"], serde_json::json!(["mcp"]));
    }

    #[test]
    fn an_owner_server_or_a_remote_codex_session_gets_no_extra_arguments() {
        for (id, program, args) in [
            ("codex", "/opt/codex", &["-c", "mcp_servers.tyller_pane={command=\"/x\"}"][..]),
            ("codex", "/opt/codex", &["--remote"][..]),
            ("codex", "/opt/codex", &["--cloud=yes"][..]),
            ("claude", "/opt/claude", &["--mcp-config={\"mcpServers\":{\"tyller_pane\":{}}}"][..]),
        ] {
            assert_eq!(tools(id, &agent(program, args), Some("/cli")), None, "{id} {args:?}");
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
        assert!(tools("codex", &agent("/opt/x/codex", &["--yolo", "-c", "a=b"]), cli).is_some());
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
        let text = format!("{} {}", fixed_start(Reach::Tools("/x")), report_line(Reach::Tools("/x")));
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
        set_report_line(&mut brief, &pasted_report_line(Reach::Cli(Some("/old/tyller-cli"))));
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
        assert!(tools_text.contains("agent_list, task_list, task_create"), "{tools_text}");
        let cli_text = fixed_start(Reach::Cli(Some("/opt/tyller cli")));
        assert_eq!(cli_text.matches("task list").count(), 1, "{cli_text}");
        assert!(!cli_text.contains("task_list"), "{cli_text}");
        for (text, assign, spawn) in [
            (&tools_text, "with agent_assign", "agent_spawn only if none is free"),
            (&cli_text, "agent assign --tab", "another only if none is free"),
        ] {
            let first = text.find("first to a free worker of the wanted agent").unwrap();
            assert!(text[first..].contains(assign) && text[first..].contains(spawn), "{text}");
            assert!(text.chars().count() <= 1240, "{}: {text}", text.chars().count());
        }
        // The first step after the plan must work while there is no worker yet.
        assert!(cli_text.find("agent spawn --tab") < cli_text.find("agent assign --tab"), "{cli_text}");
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
            assert!(text.contains(&format!("`{program} task create --title")), "{text}");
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
            "When you finish, or need an answer, run: `tyller task report --message \"<short result>\" [--artifact <file>] [--state done|question|failed]`; <file> must be in the workspace folder; only done moves the task on. Read messages: the same program with `task inbox`."
        );
        for line in [report_line(tools_reach), report_line(cli_reach)] {
            assert!(line.contains("state done|question|failed"), "{line}");
        }
        for text in [fixed_start(tools_reach), fixed_start(cli_reach)] {
            assert!(text.contains("task_create") || text.contains("task create"), "{text}");
            assert!(text.contains("task_update") || text.contains("task update"), "{text}");
            assert!(text.contains("needs_you"), "{text}");
            assert!(text.contains(START_RULES), "{text}");
            assert!(text.contains("do not end your turn before every worker has reported"), "{text}");
            assert!(text.contains("agent_spawn") || text.contains("agent spawn"), "{text}");
            assert!(text.contains("task") && text.contains("note"), "{text}");
        }
    }

    #[test]
    fn a_text_names_the_path_once_and_before_its_first_command() {
        let path = "/opt/tyller cli";
        let mut texts = vec![];
        for reach in [Reach::Tools(path), Reach::Cli(Some(path))] {
            texts.extend([fixed_start(reach), report_line(reach), pasted_report_line(reach)]);
        }
        for text in texts {
            assert_eq!(text.matches(path).count(), 1, "{text}");
            assert!(!text.contains("`tyller"), "no word stands for the program: {text}");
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
        for old in [named_cli, old_cli, old_tools, last_cli, last_tools, long_cli, &bare] {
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
}
