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
        "codex"
            if stem == "codex"
                && !has_flag(&agent.args, "--remote")
                && !has_flag(&agent.args, "--cloud") =>
        {
            Some(codex_args(&quoted))
        }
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
const START_RULES: &str =
    "If the person names the agent, do not look around first. If they give no \
    task for the worker, ask one question; never invent one.";

/// When work becomes a task and who does it. The chat and the terminal
/// coordinator both read exactly this.
pub const TASK_RULES: &str =
    "Give each accepted piece of work one task with doneMeans before work \
    starts; follow-ups reuse it. Answer plain questions and lookups directly, without a task. \
    Repo, code and long work goes to a terminal worker by default, an idle one first. Work \
    directly only if it is small or the person says so; still record that task and close it. \
    Assign parts of this request at once. Only report older backlog until the person chooses. \
    When work ends or a worker reports, continue the request or name the best next step and \
    why, or the decision you need, in one or two lines from open tasks, results and doneMeans. \
    Recommend only; never start unrequested work. Skip this after a plain question or when \
    nothing useful is left.";

/// Only the chat has the button, so a terminal never gets this rule.
pub const NEXT_STEP_RULE: &str =
    "If that next step is clear work on a known task, also end the reply with this last line: \
    [[next-step]] {\"task\":<number>,\"request\":\"<the whole request in one line, as the \
    person would send it>\"}. It becomes a button for the person; never mention it.";

pub fn fixed_start(reach: Reach<'_>) -> String {
    let program = reach.program();
    match reach {
        Reach::Tools(_) => format!(
            "You coordinate CLI workers in this Tyller Space. {TASK_RULES} {START_RULES} Use the MCP server {SERVER}: \
             agent_assign, agent_spawn, agent_wait, agent_list, task_list, task_create, \
             task_update, task_complete, and list_terminals (other open tabs). Give new work \
             first to a free worker of the wanted agent with agent_assign; agent_spawn only if none is \
             free, parts must run at the same time, it needs a clean start, or the person asks for a \
             new worker. Keep calling \
             agent_wait with its last cursor; do not end your turn before every worker has reported. \
             Pass the task_create number as task to \
             agent_assign or agent_spawn; update status with task_update; use needs_you and a note if the person must \
             answer. Without them, run the program {program} with agent spawn --tab <name> \
             --title \"<title>\" --provider <agent> --brief \"<text>\" --request-id <id> --task <n>, \
             agent assign --tab <name> --brief \"<text>\" --request-id <id>, agent wait, agent list, task create --title \"<title>\" --request-id <id>, task update \
             --task <n> --revision <r>, task complete, and terminals."
        ),
        Reach::Cli(_) => format!(
            "You coordinate CLI workers in this Tyller Space. Step 1 shows a whole command; the \
             other commands are for the same program. Options in [ ] are \
             optional; <id> is a new id you choose.\n{TASK_RULES}\n{START_RULES}\n\
             1. Record the work: `{program} task create --title \"<title>\" --request-id <id> \
             --done-means \"<checks>\"`. Its number is <n> below.\n\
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
             moves the task on), and task_inbox. For questions use recipient coordinator, or person for human decisions. \
             Without them, run the program {program} with task report --message \
             \"<short result>\" [--artifact <file>] [--state <state>], and task inbox. Chat renders Markdown. Keep reports short with headings and lists."
        ),
        // The whole command: a model that read a stand-in word ran that word.
        Reach::Cli(_) => format!(
            "{REPORT_START} run: `{program} task report --message \"<short result>\" [--artifact \
             <file>] [--state done|question|failed]`; <file> must be in the workspace folder; only \
             done moves the task on. For questions add --recipient coordinator, or --recipient person for human decisions. Chat renders Markdown. Keep reports short with headings and lists. Read messages: the same program with `task inbox`."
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
        let content_end = if end > at && bytes[end - 1] == b'\r' {
            end - 1
        } else {
            end
        };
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
mod tests;
