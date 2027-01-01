//! How an agent started by Tyller reaches this Tyller: launch arguments and
//! the texts that name the tools or the bundled CLI.

use std::path::Path;

use tyller_state::settings::AgentBrief;

use crate::modules::agent_command::ResolvedAgent;

mod brief;
pub use brief::{reports, Start, WorkerBrief};
mod split;
pub use split::{commands, Split};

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
    let worker = super::worker(id);
    let tools = worker.tools.as_ref().filter(|_| stem == worker.program)?;
    let elsewhere = tools.unless.iter().any(|flag| has_flag(&agent.args, flag));
    (!elsewhere).then(|| (tools.args)(&quoted))
}

/// The server as one setting of the command line.
pub(super) fn config_args(cli: &str) -> Vec<String> {
    vec![
        "-c".to_owned(),
        format!(
            "mcp_servers.{SERVER}={{command={cli},args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}}"
        ),
    ]
}

/// The server and its allowed tools as two options.
pub(super) fn option_args(cli: &str) -> Vec<String> {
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
    Assign parts of this request at once. A worker may split its own task: leave those parts \
    to it while it works. Only report older backlog until the person chooses. \
    When work ends or a worker reports, continue the request or name the best next step and \
    why, or the decision you need, in one or two lines from open tasks, results and doneMeans. \
    Recommend only; never start unrequested work. Skip this after a plain question or when \
    nothing useful is left. Save task PR links before Done. Tyller checks all PRs of this \
    repository for a merge at completion. Local Checks in Coordinator can read one at a \
    deadline or report a task change without starting a turn. No GitHub events arrive here.";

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
             agent_assign or agent_spawn, or give doneMeans; the brief is all a worker sees; update status with task_update; use needs_you and a note if the person must \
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
             --task <n>`, one call each; a person approves. \
             It sees only <text>.\n\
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

#[cfg(test)]
mod tests;
