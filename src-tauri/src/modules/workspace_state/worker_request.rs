//! Private 0P messages. Identity, permissions, executable and root are host-owned.
use super::coordinator_bot::Owner;
use super::worker_roles::Team;
use crate::modules::agent_adapters::reach::{self, Reach, Start, WorkerBrief};
use crate::modules::agent_adapters::{executable, launch, permission_args, Launch};
use crate::modules::agent_command;
use crate::modules::agent_resume::continue_args;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tyller_state::settings::{AgentBrief, Settings};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Request {
    pub space_id: String,
    pub activation_epoch: u64,
    pub boot_id: String,
    pub action: Action,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Action {
    Reserve {
        request_id: String,
        members: Vec<Member>,
    },
    Approve {
        request_id: String,
        approval_id: String,
        members: Vec<Member>,
    },
    Cancel {
        request_id: String,
        approval_id: String,
    },
    Takeover {
        run_id: String,
        revision: u64,
    },
    /// Ends a takeover: the coordinator that owned the run directs it again.
    ReturnRun {
        run_id: String,
        revision: u64,
    },
    StopRun {
        run_id: String,
        revision: u64,
    },
    /// The person has pasted the brief, or does not want to.
    /// The person says that a worker they gave its prompt is finished.
    MarkReported {
        run_id: String,
        revision: u64,
    },
    DismissBrief {
        run_id: String,
        revision: u64,
    },
    SendMessage {
        question_revision: Option<u32>,
        run_id: String,
        revision: u64,
        request_id: String,
        message: String,
        #[serde(default)]
        artifact: Option<String>,
    },
    ResolveArtifact {
        run_id: String,
        revision: u64,
        artifact: String,
    },
    List,
    /// The tasks of one Space for the board across Spaces.
    Board,
    /// Closed tasks older than those of the list, below the number `before`.
    ClosedTasks {
        #[serde(default)]
        before: Option<u32>,
    },
    /// Every task for a file, below the number `before`.
    ExportTasks {
        #[serde(default)]
        before: Option<u32>,
        /// Only what a cleanup with this `until` would remove.
        #[serde(default)]
        closed_until: Option<u64>,
    },
    /// New planned tasks from a file. Without `apply` it only says what would happen.
    ImportTasks {
        rows: Vec<ImportRow>,
        apply: bool,
    },
    /// The person adds a planned task.
    AddTask {
        request_id: String,
        title: String,
        #[serde(default)]
        note: String,
    },
    /// How many decisions wait for this caller, for a closed panel.
    Waiting,
    DecideStop {
        id: String,
        allow: bool,
    },
    BindCoordinator {
        pane: Option<u32>,
        #[serde(default)]
        enable: bool,
    },
    StartCoordinator {
        request_id: String,
        provider: String,
        command: String,
        #[serde(default)]
        resume: bool,
    },
    StopCoordinator {
        tab_id: u32,
    },
    ClaimProposals {
        ids: Vec<String>,
    },
    DeclineProposals {
        ids: Vec<String>,
    },
    /// What a cleanup of tasks finished at least `age` days ago would remove.
    PreviewCleanup {
        age: u32,
    },
    /// Removes exactly what the preview with this `digest` counted.
    ApplyCleanup {
        until: u64,
        digest: String,
    },
    /// The automatic cleanup of this Space.
    SetCleanup {
        on: bool,
    },
    PinWorktree {
        id: String,
        run_id: String,
        pinned: bool,
    },
    SetTaskStatus {
        task: u32,
        revision: u64,
        status: String,
        #[serde(default)]
        stop_worker: bool,
    },
    SnoozeTask {
        task: u32,
        revision: u64,
        /// Nothing ends it.
        until: Option<u64>,
    },
    AllowSession {
        ids: Vec<String>,
        commands: Vec<String>,
        at_once: u32,
        total: u32,
    },
    EndAllow,
    SetApproval {
        mode: String,
    },
    SetSubLevels {
        levels: u32,
    },
    Settings,
    DiscoverSkills,
    SaveSettings {
        team: super::worker_roles::Team,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ImportRow {
    pub title: String,
    pub note: String,
}

impl Action {
    /// What the board reads of a Space, also from another window.
    pub(super) fn only_reads(&self) -> bool {
        matches!(
            self,
            Self::Board | Self::ClosedTasks { .. } | Self::ExportTasks { .. }
        )
    }

    /// The board answers these, without the rows of the panel.
    pub(super) fn of_board(&self) -> bool {
        self.only_reads()
            || matches!(
                self,
                Self::AddTask { .. }
                    | Self::ImportTasks { .. }
                    | Self::PreviewCleanup { .. }
                    | Self::ApplyCleanup { .. }
                    | Self::SetCleanup { .. }
            )
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Member {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub tab_name: String,
    pub brief: String,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub skills: Vec<String>,
    #[serde(default)]
    pub task_skills: Vec<String>,
    /// The run this task follows up. The host alone decides whether that
    /// conversation continues.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
}

pub(super) const MAX_TITLE_CHARS: usize = 80;

/// The visible title of a task: the given one, or the first non-empty line of
/// the brief cut to 80 characters.
pub(super) fn resolve_title(title: Option<&str>, brief: &str) -> Result<String, String> {
    let value = match title {
        Some(title) => title.to_owned(),
        None => brief
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or("Task")
            .trim()
            .chars()
            .take(MAX_TITLE_CHARS)
            .collect(),
    };
    if value.trim().is_empty() || value.chars().count() > MAX_TITLE_CHARS {
        return Err("invalid_params".into());
    }
    if value.chars().any(char::is_control) {
        return Err("invalid_params".into());
    }
    Ok(value)
}

pub(super) fn fingerprint(value: impl Serialize) -> Result<String, String> {
    let bytes = serde_json::to_vec(&value).map_err(|_| "invalid_request")?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn check_batch(members: &[Member]) -> Result<(), String> {
    if !(1..=crate::modules::agent_tasks::MAX_BATCH_MEMBERS).contains(&members.len()) {
        return Err("expected one to four workers".into());
    }
    let mut names = std::collections::HashSet::new();
    for m in members {
        if m.tab_name.is_empty()
            || m.tab_name.len() > 64
            || m.tab_name.trim() != m.tab_name
            || m.tab_name.chars().any(char::is_control)
            || !names.insert(m.tab_name.to_lowercase())
        {
            return Err("invalid or duplicate tab name".into());
        }
    }
    Ok(())
}

/// The scope of a worker in the agent settings: only local Spaces have workers.
pub(super) const WORKER_SCOPE: &str = "local";

/// What the owner reviews, rebuilt from the saved settings at every step. The
/// digest covers all of it, so approval starts exactly what was shown.
pub(super) struct Review {
    pub members: Vec<Member>,
    pub launches: Vec<Launch>,
    /// Which launches continue an old conversation; their `argv` holds the id,
    /// so the digest covers this too.
    pub continues: Vec<bool>,
    /// Whether each launch really gets the MCP server arguments.
    pub tools: Vec<bool>,
    pub digest: String,
    /// The parts of each brief; none for a worker without a Coordinator.
    briefs: Vec<Option<WorkerBrief>>,
}

impl Review {
    /// Puts what is known only at the start into one brief. Not in the digest,
    /// as others come and go between the review and the approval.
    pub fn complete(&mut self, i: usize, start: Start) {
        let Some(Some(brief)) = self.briefs.get_mut(i) else {
            return;
        };
        brief.start = start;
        let old = std::mem::replace(&mut self.members[i].brief, brief.render());
        for word in &mut self.launches[i].argv {
            if *word == old {
                word.clone_from(&self.members[i].brief);
            }
        }
    }
}

/// A shell looks the program up on the PATH set in front of it; the last one
/// counts. Windows variable names ignore case. Returns the display command,
/// with the options Tyller adds.
pub(super) fn with_program(agent: &mut agent_command::ResolvedAgent) -> Result<String, String> {
    let path = agent
        .env
        .iter()
        .rev()
        .find(|(name, _)| name == "PATH" || cfg!(windows) && name.eq_ignore_ascii_case("PATH"));
    let program = executable(&agent.program, path.map(|(_, value)| value.as_str()))
        .map_err(|e| e.to_string())?;
    for option in permission_args(&program, &agent.args, agent.permission) {
        agent.command = format!("{} {option}", agent.command);
    }
    if path.is_some() && program != agent.program {
        agent.command = format!("{} (starts {program})", agent.command);
    }
    agent.program = program;
    Ok(agent.command.clone())
}

/// The command the list and the reserve reply show for one provider.
pub(super) fn display_command(settings: &Settings, provider: &str) -> Option<String> {
    let mut agent = agent_command::resolve(settings, provider, WORKER_SCOPE).ok()?;
    with_program(&mut agent).ok()
}

/// Whether a follow-up with this resume id continues its conversation.
pub(super) fn continues(settings: &Settings, provider: &str, resume: Option<&str>) -> bool {
    let Some(id) = resume else {
        return false;
    };
    agent_command::resolve(settings, provider, WORKER_SCOPE)
        .ok()
        .and_then(|agent| continue_args(provider, &agent, id))
        .is_some()
}

/// Whether this member's launch, including a continued conversation, really
/// gets the MCP server arguments.
pub(super) fn launch_tools(
    settings: &Settings,
    provider: &str,
    resume: Option<&str>,
    cli: Option<&str>,
) -> bool {
    let Ok(mut agent) = agent_command::resolve(settings, provider, WORKER_SCOPE) else {
        return false;
    };
    let args = resume.and_then(|id| continue_args(provider, &agent, id));
    if let Some(args) = args {
        agent.args = args;
    }
    if with_program(&mut agent).is_err() {
        return false;
    }
    reach::tools(provider, &agent, cli).is_some()
}

pub(super) struct ReviewScope<'a> {
    /// The name of the Space, as the person reads it.
    pub space: &'a str,
    pub root: &'a str,
    pub session: &'a str,
    pub epoch: u64,
    pub coordinator: Option<Owner>,
    pub cli: Option<&'a str>,
}

pub(super) fn review(
    scope: &ReviewScope<'_>,
    team: &Team,
    settings: &Settings,
    members: &[Member],
    resumes: &[Option<String>],
) -> Result<Review, String> {
    let mut members = super::team_store::compose(team, members)?;
    check_batch(&members)?;
    let mut continues = Vec::new();
    let mut tools = Vec::with_capacity(members.len());
    let mut launches = Vec::with_capacity(members.len());
    let mut briefs = Vec::with_capacity(members.len());
    for (i, member) in members.iter_mut().enumerate() {
        let mut agent = agent_command::resolve(settings, &member.provider, WORKER_SCOPE)
            .map_err(|e| format!("{}: {e}", e.code()))?;
        let session = resumes.get(i).and_then(Option::as_deref);
        let args = session.and_then(|id| continue_args(&member.provider, &agent, id));
        continues.push(args.is_some());
        if let Some(args) = args {
            agent.args = args;
        }
        with_program(&mut agent)?;
        let member_tools = if team.mcp && scope.coordinator.is_some() {
            let found = reach::tools(&member.provider, &agent, scope.cli);
            let way = Reach::for_launch(found.is_some(), scope.cli);
            let pasted = matches!(agent.brief, AgentBrief::Manual { auto: false });
            let brief = WorkerBrief {
                space: scope.space.to_owned(),
                name: member.tab_name.clone(),
                title: member.title.clone().unwrap_or_default(),
                start: Start {
                    task: member.task,
                    ..Start::default()
                },
                reports: reach::reports(way, pasted),
                parts: reach::commands(way, &settings.agent_name(&member.provider)),
                text: std::mem::take(&mut member.brief),
            };
            member.brief = brief.render();
            briefs.push(Some(brief));
            if member.brief.len() > super::worker_roles::MAX_PROMPT_BYTES {
                return Err("prompt_too_large".into());
            }
            found
        } else {
            briefs.push(None);
            None
        };
        tools.push(member_tools.is_some());
        launches.push(
            launch(
                agent,
                member.model.as_deref(),
                &member.brief,
                member_tools.as_deref().unwrap_or_default(),
            )
            .map_err(|e| e.to_string())?,
        );
    }
    let digest = fingerprint((
        &scope.coordinator,
        team.revision,
        scope.root,
        &members,
        &launches,
        scope.session,
        scope.epoch,
    ))?;
    Ok(Review {
        members,
        launches,
        continues,
        tools,
        digest,
        briefs,
    })
}

/// A member as the panel shows it. `command` goes out only: `Member` has no
/// such field, so a request that carries one is refused.
pub(super) fn shown(member: &Member, command: Option<&str>) -> serde_json::Value {
    let mut value = serde_json::json!(member);
    if let Some(command) = command {
        value["command"] = command.into();
    }
    value
}

impl Serialize for Owner {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Terminal(pty) => ("terminal", pty).serialize(serializer),
            Self::Bot(space, activation) => {
                ("bot", &space.id, &space.root, activation).serialize(serializer)
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
