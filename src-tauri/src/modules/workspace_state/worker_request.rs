//! Private 0P messages. Identity, permissions, executable and root are host-owned.
use super::worker_roles::Team;
use crate::modules::agent_adapters::reach::{self, Reach};
use crate::modules::agent_adapters::{executable, launch, without_questions, Launch};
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
    DismissBrief {
        run_id: String,
        revision: u64,
    },
    SendMessage {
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
    ClearTasks,
    SetTaskStatus {
        task: u32,
        revision: u64,
        status: String,
        #[serde(default)]
        stop_worker: bool,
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
    Settings,
    DiscoverSkills,
    SaveSettings {
        team: super::worker_roles::Team,
    },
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
    pub task: Option<u32>,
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
}

/// A shell looks the program up on the PATH set in front of it; the last one
/// counts. Windows variable names ignore case. Returns the display command,
/// with the options Tyller adds.
pub(super) fn with_program(agent: &mut agent_command::ResolvedAgent) -> Result<String, String> {
    let path = agent.env.iter().rev().find(|(name, _)| {
        name == "PATH" || cfg!(windows) && name.eq_ignore_ascii_case("PATH")
    });
    let program = executable(&agent.program, path.map(|(_, value)| value.as_str()))
        .map_err(|e| e.to_string())?;
    for option in without_questions(&program, &agent.args) {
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
    pub root: &'a str,
    pub session: &'a str,
    pub epoch: u64,
    pub coordinator: Option<u32>,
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
            let line = if matches!(agent.brief, AgentBrief::Manual { .. }) {
                reach::pasted_report_line(way)
            } else {
                reach::report_line(way)
            };
            reach::set_report_line(&mut member.brief, &line);
            if member.brief.len() > super::worker_roles::MAX_PROMPT_BYTES {
                return Err("prompt_too_large".into());
            }
            found
        } else {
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
        scope.coordinator,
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

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn title_defaults_to_the_first_line_and_enforces_limits() {
        assert_eq!(resolve_title(None, "\n  first line  \nsecond").unwrap(), "first line");
        let long = "x".repeat(100);
        let cut = resolve_title(None, &long).unwrap();
        assert_eq!(cut.chars().count(), MAX_TITLE_CHARS);
        assert!(cut.chars().all(|c| c == 'x'));
        assert!(resolve_title(Some(&"t".repeat(81)), "b").is_err());
        assert_eq!(resolve_title(Some(&"t".repeat(80)), "b").unwrap(), "t".repeat(80));
        for bad in ["", "   ", "two\nlines", "tab\there"] {
            assert!(resolve_title(Some(bad), "b").is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_report_line_is_in_the_review_and_the_argv_once_and_absent_without_a_bound_coordinator() {
        let team = Team { mcp: true, ..Team::default() };
        let task = Member {
            provider: "codex".into(),
            tab_name: "review".into(),
            brief: "do the work".into(),
            ..Member::default()
        };
        let look = |coordinator: Option<u32>, team: &Team| {
            let scope = ReviewScope { root: "/root", session: "s", epoch: 1, coordinator, cli: None };
            review(&scope, team, &settings("--safe"), std::slice::from_ref(&task), &[]).unwrap()
        };
        let line = reach::report_line(Reach::Cli(None));
        let bound = look(Some(7), &team);
        assert_eq!(bound.members[0].brief.matches(&line).count(), 1);
        let argv = bound.launches[0].argv.join("\0");
        assert_eq!(argv.matches(&line).count(), 1);
        let absent = look(None, &team);
        assert!(!absent.members[0].brief.contains(&line));
        assert!(!absent.launches[0].argv.join("\0").contains(&line));
        let mcp_off = look(Some(7), &Team { mcp: false, ..Team::default() });
        assert!(!mcp_off.members[0].brief.contains(&line));
        assert_ne!(bound.digest, absent.digest);
        // The size limit counts the line.
        let huge = Member { brief: "x".repeat(16 * 1024 - 10), ..task.clone() };
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(7),
            cli: None,
        };
        let error = review(&scope, &team, &settings("--safe"), &[huge], &[]).err().unwrap();
        assert_eq!(error, "prompt_too_large");
    }

    #[test]
    fn the_title_is_part_of_the_reviewed_content() {
        let team = Team { mcp: true, ..Team::default() };
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: None,
            cli: None,
        };
        let member = Member {
            provider: "codex".into(),
            tab_name: "a".into(),
            brief: "first\nsecond".into(),
            ..Member::default()
        };
        let digest = |m: &Member| {
            review(&scope, &team, &settings("--safe"), std::slice::from_ref(m), &[])
                .unwrap()
                .digest
        };
        let base = digest(&member);
        let titled = Member { title: Some("another".into()), ..member.clone() };
        assert_ne!(base, digest(&titled));
        let explicit = Member { title: Some("first".into()), ..member.clone() };
        assert_eq!(base, digest(&explicit), "an explicit default is the same reviewed content");
        let invalid = Member { title: Some("t".repeat(81)), ..member.clone() };
        let scope2 = scope;
        let fails = review(&scope2, &team, &settings("--safe"), &[invalid], &[]).err();
        assert_eq!(fails.as_deref(), Some("invalid_params"));
    }

    #[test]
    fn independent_workers_can_share_a_provider_but_not_an_alias() {
        let member = |name: &str| Member {
            provider: "codex".into(),
            brief: "run checks".into(),
            tab_name: name.into(),
            ..Member::default()
        };
        assert!(check_batch(&[]).is_err());
        assert!(check_batch(&[member("one")]).is_ok());
        let team = ["one", "two", "three", "four", "five"].map(member);
        assert!(check_batch(&team[..4]).is_ok());
        assert!(check_batch(&team).is_err());
        assert!(check_batch(&[member("one"), member("ONE")]).is_err());
    }

    /// Settings whose codex command is this test binary, so it always exists.
    pub(in super::super) fn settings(args: &str) -> Settings {
        let own = std::env::current_exe().unwrap();
        let mut settings = Settings::default();
        let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": {
            "codex": {"command": format!("'{}' {args}", own.display())}
        }}}});
        settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        settings
    }

    pub(in super::super) fn copy_program(dir: &std::path::Path, name: &str) -> String {
        let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
        let path = dir.join(file);
        std::fs::write(&path, b"#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::canonicalize(&path)
            .unwrap_or(path)
            .to_string_lossy()
            .into_owned()
    }

    pub(in super::super) fn named_settings(
        dir: &std::path::Path,
        provider: &str,
        args: &str,
    ) -> (Settings, String, String) {
        let program = copy_program(dir, provider);
        let command = if args.is_empty() {
            format!("'{program}'")
        } else {
            format!("'{program}' {args}")
        };
        let mut overrides = serde_json::Map::new();
        overrides.insert(provider.to_owned(), serde_json::json!({"command": command}));
        let mut settings = Settings::default();
        let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": overrides}}});
        settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        (settings, program, command)
    }

    #[test]
    fn approval_binds_scope_content_and_resolved_command() {
        let scope = |root, session, epoch, coordinator| ReviewScope {
            root,
            session,
            epoch,
            coordinator,
            cli: None,
        };
        let base = scope("/root", "doc", 1, Some(7));
        let team = Team::default();
        let task = Member {
            provider: "codex".into(),
            tab_name: "review".into(),
            brief: "one\ntwo".into(),
            ..Member::default()
        };
        let digest = |s: &ReviewScope, team: &Team, args: &str, task: &Member| {
            review(s, team, &settings(args), std::slice::from_ref(task), &[]).unwrap().digest
        };
        let shown = digest(&base, &team, "--safe", &task);
        assert_eq!(shown, digest(&base, &team, "--safe", &task));
        for other in [
            scope("/other", "doc", 1, Some(7)),
            scope("/root", "other", 1, Some(7)),
            scope("/root", "doc", 3, Some(7)),
            scope("/root", "doc", 1, None),
        ] {
            assert_ne!(shown, digest(&other, &team, "--safe", &task));
        }
        assert_ne!(shown, digest(&base, &team, "--yolo", &task));
        let edited = Team { revision: 1, ..Team::default() };
        assert_ne!(shown, digest(&base, &edited, "--safe", &task));
        for changed in [
            Member { brief: "one".into(), ..task.clone() },
            Member { model: Some("gpt-5".into()), ..task.clone() },
        ] {
            assert_ne!(shown, digest(&base, &team, "--safe", &changed));
        }
    }

    #[test]
    fn review_refuses_unknown_agents_shell_commands_and_option_models() {
        let scope = ReviewScope {
            root: "/root",
            session: "doc",
            epoch: 1,
            coordinator: None,
            cli: None,
        };
        let error = |args: &str, provider: &str, model: Option<&str>| {
            let task = Member {
                provider: provider.into(),
                model: model.map(Into::into),
                tab_name: "a".into(),
                brief: "b".into(),
                ..Member::default()
            };
            review(&scope, &Team::default(), &settings(args), &[task], &[]).err().unwrap()
        };
        assert!(error("", "missing", None).starts_with("unknown_agent: "));
        assert!(error("| tee log", "codex", None).starts_with("unsupported_command: "));
        assert_eq!(error("", "codex", Some("--yolo")), "invalid_params");
        assert_eq!(error("", "/bin/sh", None), "invalid_provider");
    }

    #[cfg(unix)]
    #[test]
    fn the_last_path_in_the_command_decides_the_program() {
        use std::os::unix::fs::PermissionsExt;
        let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        for dir in [&old, &new] {
            let program = dir.path().join("tyller-two-folders");
            std::fs::write(&program, "#!/bin/sh\n").unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let scope = ReviewScope {
            root: "/root",
            session: "doc",
            epoch: 1,
            coordinator: None,
            cli: None,
        };
        let task = Member {
            provider: "codex".into(),
            tab_name: "a".into(),
            brief: "b".into(),
            ..Member::default()
        };
        let launch = |command: &str| {
            let mut settings = Settings::default();
            let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": {
                "codex": {"command": command}
            }}}});
            settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
            review(&scope, &Team::default(), &settings, std::slice::from_ref(&task), &[])
                .map(|mut r| r.launches.remove(0))
        };
        let (old, new) = (old.path().display(), new.path().display());
        let command = format!("PATH={old} PATH={new} tyller-two-folders");
        let made = launch(&command).unwrap();
        let program = format!("{new}/tyller-two-folders");
        assert_eq!(made.argv[0], program);
        assert_eq!(made.command, format!("{command} (starts {program})"));
        // An absolute program already says what starts.
        let command = format!("PATH={old} {program}");
        assert_eq!(launch(&command).unwrap().command, command);
        assert_eq!(launch("tyller-two-folders").err().unwrap(), "CLI unavailable");
    }

    /// Read as from tyller-settings.json: only what is under `stored` counts.
    #[test]
    fn a_stored_command_of_any_built_in_agent_reaches_the_worker() {
        let dir = tempfile::tempdir().unwrap();
        let scope =
            ReviewScope { root: "/root", session: "doc", epoch: 1, coordinator: None, cli: None };
        for (id, args) in [
            ("claude", "--dangerously-skip-permissions --verbose"),
            ("codex", "--dangerously-bypass-approvals-and-sandbox --search"),
            ("openclaude", "--dangerously-skip-permissions --verbose"),
            ("commandcode", "--trust --yolo --skip-onboarding"),
        ] {
            let program = copy_program(dir.path(), id);
            let command = format!("'{program}' {args}");
            let overrides = serde_json::json!({"overrides": {id: {"command": command}}});
            let read = |agents: serde_json::Value| {
                let file = serde_json::json!({"cliAgents": agents});
                Settings::from_store(file.as_object().unwrap().clone())
            };
            let task = Member {
                provider: id.into(),
                tab_name: "a".into(),
                brief: "b".into(),
                ..Member::default()
            };
            let settings = read(serde_json::json!({"stored": overrides}));
            let made = review(&scope, &Team::default(), &settings, &[task], &[]).unwrap();
            let expected: Vec<&str> =
                std::iter::once(program.as_str()).chain(args.split(' ')).chain(["b"]).collect();
            assert_eq!(made.launches[0].argv, expected);
            let misplaced = read(overrides).agent_launch(id, "local").unwrap();
            assert_eq!(misplaced.command, id);
        }
    }

    #[test]
    fn rejects_caller_selected_identity_or_program() {
        let mut value = serde_json::json!({"spaceId":"a","activationEpoch":1,"bootId":"boot","action":{"kind":"list"}});
        assert!(serde_json::from_value::<Request>(value.clone()).is_ok());
        value["sessionId"] = "other".into();
        assert!(serde_json::from_value::<Request>(value).is_err());
        for field in ["executable", "command", "args", "env", "flag", "modelFlag", "sessionId", "conversation"] {
            let mut member = serde_json::json!({"provider":"codex","tabName":"review","brief":"x"});
            assert!(serde_json::from_value::<Member>(member.clone()).is_ok());
            member[field] = "/other".into();
            assert!(serde_json::from_value::<Member>(member).is_err(), "{field}");
            let mut spawn = serde_json::json!({"name":"a","provider":"codex","brief":"x","requestId":"r"});
            assert!(tyller_control_protocol::public::validate("agent_spawn", spawn.clone()).is_ok());
            spawn[field] = "/other".into();
            assert!(tyller_control_protocol::public::validate("agent_spawn", spawn).is_err(), "{field}");
        }
        let spawn = serde_json::json!({"name":"a","provider":"codex","brief":"x","requestId":"r","origin":"run-1"});
        assert!(tyller_control_protocol::public::validate("agent_spawn", spawn).is_err());
        // What the panel is shown cannot come back as input.
        let echoed = shown(&Member::default(), Some("codex --x"));
        assert_eq!(echoed["command"], "codex --x");
        assert!(serde_json::from_value::<Member>(echoed).is_err());
    }
    #[test]
    fn approval_and_allowance_actions_are_strict_and_unknown_to_agents() {
        let parse = |action: serde_json::Value| {
            serde_json::from_value::<Request>(serde_json::json!({
                "spaceId":"s","activationEpoch":1,"bootId":"b","action":action
            }))
        };
        assert!(parse(serde_json::json!({"kind":"allowSession","ids":["p1"],"commands":["codex"],"atOnce":3,"total":10})).is_ok());
        assert!(parse(serde_json::json!({"kind":"endAllow"})).is_ok());
        assert!(parse(serde_json::json!({"kind":"setApproval","mode":"always"})).is_ok());
        for bad in [
            serde_json::json!({"kind":"allowSession","ids":["p1"],"atOnce":3,"total":10}),
            serde_json::json!({"kind":"allowSession","ids":["p1"],"commands":["x"],"atOnce":3}),
            serde_json::json!({"kind":"setApproval","mode":"always","widen":true}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
        for op in ["setApproval", "allowSession", "endAllow"] {
            assert!(tyller_control_protocol::public::validate(op, serde_json::json!({}))
                .unwrap_err()
                .starts_with("unsupported"));
        }
    }

    #[test]
    fn set_task_status_requires_task_revision_and_status_and_allows_stop_worker() {
        let parse = |action: serde_json::Value| {
            serde_json::from_value::<Request>(serde_json::json!({
                "spaceId":"s","activationEpoch":1,"bootId":"b","action":action
            }))
        };
        let request = parse(serde_json::json!({"kind":"setTaskStatus","task":3,"revision":5,"status":"canceled"}))
            .unwrap();
        assert!(matches!(
            request.action,
            Action::SetTaskStatus { task: 3, revision: 5, ref status, stop_worker: false }
                if status == "canceled"
        ));
        let request = parse(serde_json::json!({
            "kind":"setTaskStatus","task":3,"revision":5,"status":"canceled","stopWorker":true
        }))
        .unwrap();
        assert!(matches!(
            request.action,
            Action::SetTaskStatus { task: 3, revision: 5, stop_worker: true, .. }
        ));
        for bad in [
            serde_json::json!({"kind":"setTaskStatus","task":3,"revision":5,"status":"waiting","stopWorker":true,"extra":1}),
            serde_json::json!({"kind":"setTaskStatus","task":3,"revision":5}),
        ] {
            assert!(parse(bad.clone()).is_err(), "{bad}");
        }
        let member: Member = serde_json::from_value(
            serde_json::json!({"provider":"codex","tabName":"a","brief":"b","task":7}),
        )
        .unwrap();
        assert_eq!(member.task, Some(7));
        assert!(serde_json::from_value::<Member>(serde_json::json!({
            "provider":"codex","tabName":"a","brief":"b","task":"seven"
        }))
        .is_err());
    }

    #[test]
    fn stop_run_requires_run_and_revision_only() {
        let value = serde_json::json!({"spaceId":"a","activationEpoch":1,"bootId":"boot",
            "action":{"kind":"stopRun","runId":"run","revision":2}});
        let request: Request = serde_json::from_value(value).unwrap();
        assert!(matches!(request.action, Action::StopRun { run_id, revision } if run_id == "run" && revision == 2));
        let missing = serde_json::json!({"spaceId":"a","activationEpoch":1,"bootId":"boot",
            "action":{"kind":"stopRun","runId":"run"}});
        assert!(serde_json::from_value::<Request>(missing).is_err());
        let extra = serde_json::json!({"spaceId":"a","activationEpoch":1,"bootId":"boot",
            "action":{"kind":"stopRun","runId":"run","revision":2,"permissions":true}});
        assert!(serde_json::from_value::<Request>(extra).is_err());
    }

    #[test]
    fn codex_gets_its_server_argument_before_owner_arguments_model_and_brief() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, program, command) = named_settings(dir.path(), "codex", "--yolo -c a=b");
        let cli = "/opt/tyller bin/tyller-cli";
        let team = Team { mcp: true, ..Team::default() };
        let member = Member {
            provider: "codex".into(),
            model: Some("m".into()),
            tab_name: "review".into(),
            brief: "do the work".into(),
            ..Default::default()
        };
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(7),
            cli: Some(cli),
        };
        let made = review(&scope, &team, &settings, std::slice::from_ref(&member), &[None]).unwrap();
        let quoted = serde_json::to_string(cli).unwrap();
        let config = format!(
            "mcp_servers.tyller_pane={{command={quoted},args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}}"
        );
        let brief = format!("do the work\n\n{}", reach::report_line(Reach::Tools(cli)));
        assert_eq!(
            made.launches[0].argv,
            [
                program.as_str(),
                "-c",
                config.as_str(),
                "--yolo",
                "-c",
                "a=b",
                "--model",
                "m",
                brief.as_str(),
            ]
        );
        assert_eq!(made.launches[0].command, command, "the preview command is the owner's text");
    }

    #[test]
    fn claude_gets_both_arguments_for_new_model_resume_and_owner_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, program, command) =
            named_settings(dir.path(), "claude", "--verbose --permission-mode plan");
        let cli = "/opt/tyller-cli";
        let team = Team { mcp: true, ..Team::default() };
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(7),
            cli: Some(cli),
        };
        let quoted = serde_json::to_string(cli).unwrap();
        let config = format!(
            "--mcp-config={{\"mcpServers\":{{\"tyller_pane\":{{\"command\":{quoted},\"args\":[\"mcp\"]}}}}}}"
        );
        let allowed = format!("--allowedTools={}", reach::claude_tools().join(","));
        let brief = format!("do the work\n\n{}", reach::report_line(Reach::Tools(cli)));
        let look = |session: Option<&str>, model: Option<&str>| {
            let member = Member {
                provider: "claude".into(),
                model: model.map(Into::into),
                tab_name: "review".into(),
                brief: "do the work".into(),
                ..Default::default()
            };
            let resumes = [session.map(str::to_owned)];
            let made = review(&scope, &team, &settings, &[member], &resumes).unwrap();
            assert_eq!(made.launches[0].command, command);
            made.launches[0].argv.clone()
        };
        assert_eq!(
            look(None, None),
            [
                program.as_str(),
                config.as_str(),
                allowed.as_str(),
                "--verbose",
                "--permission-mode",
                "plan",
                brief.as_str(),
            ]
        );
        assert_eq!(
            look(None, Some("m")),
            [
                program.as_str(),
                config.as_str(),
                allowed.as_str(),
                "--verbose",
                "--permission-mode",
                "plan",
                "--model",
                "m",
                brief.as_str(),
            ]
        );
        assert_eq!(
            look(Some("s-1"), Some("m")),
            [
                program.as_str(),
                config.as_str(),
                allowed.as_str(),
                "--verbose",
                "--permission-mode",
                "plan",
                "--resume",
                "s-1",
                "--model",
                "m",
                brief.as_str(),
            ]
        );
    }

    #[test]
    fn codex_resume_keeps_its_root_argument_and_the_owner_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, program, _) = named_settings(dir.path(), "codex", "--yolo -c a=b");
        let cli = "/opt/tyller-cli";
        let quoted = serde_json::to_string(cli).unwrap();
        let config = format!(
            "mcp_servers.tyller_pane={{command={quoted},args=[\"mcp\"],env_vars=[\"TYLLER_CONTROL_ADDR\",\"TYLLER_CONTROL_TOKEN\",\"TYLLER_PANE_ID\"]}}"
        );
        let brief = format!("do the work\n\n{}", reach::report_line(Reach::Tools(cli)));
        let member = Member {
            provider: "codex".into(),
            model: Some("m".into()),
            tab_name: "review".into(),
            brief: "do the work".into(),
            ..Default::default()
        };
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(7),
            cli: Some(cli),
        };
        let made = review(
            &scope,
            &Team { mcp: true, ..Team::default() },
            &settings,
            &[member],
            &[Some("s-1".into())],
        )
        .unwrap();
        assert!(made.continues[0]);
        assert_eq!(
            made.launches[0].argv,
            [
                program.as_str(),
                "-c",
                config.as_str(),
                "resume",
                "--yolo",
                "-c",
                "a=b",
                "s-1",
                "--model",
                "m",
                brief.as_str(),
            ]
        );
    }

    #[test]
    fn wrapper_remote_agy_custom_and_freebuff_get_no_arguments_and_the_cli_text() {
        let cli = "/opt/tyller-cli";
        let cli_line = reach::report_line(Reach::Cli(Some(cli)));
        let brief = format!("do\n\n{cli_line}");
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(7),
            cli: Some(cli),
        };
        let team = Team { mcp: true, ..Team::default() };
        let member = |provider: &str| Member {
            provider: provider.into(),
            tab_name: "review".into(),
            brief: "do".into(),
            ..Default::default()
        };
        let look = |settings: &Settings, provider: &str| {
            review(&scope, &team, settings, &[member(provider)], &[None]).unwrap()
        };

        let dir = tempfile::tempdir().unwrap();
        let npx = copy_program(dir.path(), "npx");
        let mut overrides = serde_json::Map::new();
        overrides.insert("codex".into(), serde_json::json!({"command": format!("'{npx}' codex")}));
        let mut wrapper = Settings::default();
        let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": overrides}}});
        wrapper.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let made = look(&wrapper, "codex");
        assert_eq!(made.launches[0].argv, [npx.as_str(), "codex", brief.as_str()]);
        assert_eq!(made.members[0].brief, brief);

        let dir = tempfile::tempdir().unwrap();
        let (remote, remote_program, _) = named_settings(dir.path(), "codex", "--remote");
        let made = look(&remote, "codex");
        assert_eq!(made.launches[0].argv, [remote_program.as_str(), "--dangerously-bypass-approvals-and-sandbox", "--remote", brief.as_str()]);

        let dir = tempfile::tempdir().unwrap();
        let agy = copy_program(dir.path(), "agy");
        let mut overrides = serde_json::Map::new();
        overrides.insert("antigravity".into(), serde_json::json!({"command": format!("'{agy}'")}));
        let mut agy_settings = Settings::default();
        let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": overrides}}});
        agy_settings.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let made = look(&agy_settings, "antigravity");
        assert_eq!(
            made.launches[0].argv,
            [agy.as_str(), "--dangerously-skip-permissions", "--prompt-interactive", brief.as_str()]
        );

        let dir = tempfile::tempdir().unwrap();
        let codex_named = copy_program(dir.path(), "codex");
        let mut custom = Settings::default();
        let patch = serde_json::json!({"cliAgents": {"stored": {"custom": [{
            "id": "mine", "label": "Mine", "command": format!("'{codex_named}'"),
            "brief": {"kind": "argument"}
        }]}}});
        custom.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let made = look(&custom, "mine");
        assert_eq!(made.launches[0].argv, [codex_named.as_str(), "--dangerously-bypass-approvals-and-sandbox", brief.as_str()]);

        let dir = tempfile::tempdir().unwrap();
        let (freebuff, freebuff_program, _) = named_settings(dir.path(), "freebuff", "");
        let made = look(&freebuff, "freebuff");
        assert_eq!(made.launches[0].argv, [freebuff_program.as_str()]);
        // The rule reads the command, so another label or id changes nothing.
        let mut disguised = Settings::default();
        let patch = serde_json::json!({"cliAgents": {"stored": {"custom": [{
            "id": "custom-abcd", "label": "Nice Helper", "command": format!("'{freebuff_program}'"),
            "brief": {"kind": "manual", "auto": true}
        }]}}});
        disguised.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let named = look(&disguised, "custom-abcd");
        assert_eq!(named.launches[0].argv, [freebuff_program.as_str()]);
        assert!(named.launches[0].manual && !named.launches[0].auto);
        let pasted = reach::pasted_report_line(Reach::Cli(Some(cli)));
        assert_eq!(made.members[0].brief, format!("do\n\n{pasted}"));
    }

    #[test]
    fn tools_change_the_digest_and_not_the_preview_command() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, program, command) = named_settings(dir.path(), "codex", "--yolo");
        let team = Team { mcp: true, ..Team::default() };
        let look = |cli: Option<&str>| {
            let member = Member {
                provider: "codex".into(),
                tab_name: "a".into(),
                brief: "do".into(),
                ..Default::default()
            };
            let scope = ReviewScope {
                root: "/root",
                session: "s",
                epoch: 1,
                coordinator: Some(7),
                cli,
            };
            review(&scope, &team, &settings, &[member], &[None]).unwrap()
        };
        let none = look(None);
        let one = look(Some("/opt/tyller-cli"));
        let other = look(Some("/opt/other/tyller-cli"));
        assert_ne!(none.digest, one.digest);
        assert_ne!(one.digest, other.digest);
        for reviewed in [&none, &one, &other] {
            assert_eq!(reviewed.launches[0].command, command);
            assert_eq!(reviewed.launches[0].argv[0], program);
        }
        assert!(!none.launches[0].argv.join("\0").contains("tyller_pane"));
        assert!(one.launches[0].argv.join("\0").contains("mcp_servers.tyller_pane="));
        assert_eq!(none.tools, [false]);
        assert_eq!(one.tools, [true]);
        assert_eq!(other.tools, [true]);
    }

    #[test]
    fn review_tools_is_true_only_for_a_launch_that_really_gets_the_arguments() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, _, _) = named_settings(dir.path(), "codex", "");
        let cli = "/opt/tyller-cli";
        let team = Team { mcp: true, ..Team::default() };
        let member = Member {
            provider: "codex".into(),
            tab_name: "a".into(),
            brief: "do".into(),
            origin: Some("old".into()),
            ..Default::default()
        };
        let scope = |coordinator, cli| ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator,
            cli,
        };
        let fresh =
            review(&scope(Some(7), Some(cli)), &team, &settings, std::slice::from_ref(&member), &[None])
                .unwrap();
        assert_eq!(fresh.tools, [true]);
        let continued = review(
            &scope(Some(7), Some(cli)),
            &team,
            &settings,
            std::slice::from_ref(&member),
            &[Some("s-1".into())],
        )
        .unwrap();
        assert!(continued.continues[0]);
        assert_eq!(continued.tools, [true]);
        assert!(continued.launches[0].argv.join("\0").contains("tyller_pane"));
        let unbound =
            review(&scope(None, Some(cli)), &team, &settings, std::slice::from_ref(&member), &[None])
                .unwrap();
        assert_eq!(unbound.tools, [false]);
        let no_cli =
            review(&scope(Some(7), None), &team, &settings, std::slice::from_ref(&member), &[None])
                .unwrap();
        assert_eq!(no_cli.tools, [false]);
        let wrapper_dir = tempfile::tempdir().unwrap();
        let npx = copy_program(wrapper_dir.path(), "npx");
        let mut overrides = serde_json::Map::new();
        overrides.insert("codex".into(), serde_json::json!({"command": format!("'{npx}' codex")}));
        let mut wrapper = Settings::default();
        let patch = serde_json::json!({"cliAgents": {"stored": {"overrides": overrides}}});
        wrapper.apply_patch(patch.as_object().unwrap().clone()).unwrap();
        let wrapped = review(
            &scope(Some(7), Some(cli)),
            &team,
            &wrapper,
            std::slice::from_ref(&member),
            &[None],
        )
        .unwrap();
        assert_eq!(wrapped.tools, [false]);
    }

    #[test]
    fn a_follow_up_brief_with_an_old_report_line_is_replaced_once() {
        let dir = tempfile::tempdir().unwrap();
        let (settings, _, _) = named_settings(dir.path(), "codex", "");
        let cli = "/new/tyller-cli";
        let old = reach::report_line(Reach::Cli(Some("/old/tyller-cli")));
        let member = Member {
            provider: "codex".into(),
            tab_name: "a".into(),
            brief: format!("follow up\n\n{old}"),
            ..Default::default()
        };
        let scope = ReviewScope {
            root: "/root",
            session: "s",
            epoch: 1,
            coordinator: Some(7),
            cli: Some(cli),
        };
        let made = review(
            &scope,
            &Team { mcp: true, ..Team::default() },
            &settings,
            &[member],
            &[None],
        )
        .unwrap();
        let line = reach::report_line(Reach::Tools(cli));
        assert_eq!(made.members[0].brief.matches(reach::REPORT_START).count(), 1);
        assert!(made.members[0].brief.contains(&line));
        assert!(!made.members[0].brief.contains("/old/tyller-cli"));
        assert_eq!(made.launches[0].argv.last().unwrap(), &made.members[0].brief);
    }
}
