//! A made-up agent. Shared code names it nowhere, so the tests that start it
//! prove that a new agent needs only its entry.

use super::super::{launch, AgentBrief, AgentPermission, ResolvedAgent};
use super::*;

pub(super) const WORKER: Worker = Worker {
    id: "test-agent",
    program: "test-agent-cli",
    full_access: &[("--no-questions", &["--ask"])],
    auto: &["--safe"],
    decided: Some(|args| args.iter().any(|arg| arg == "policy")),
    tools: Some(Tools {
        args: |cli| vec![format!("--server={cli}")],
        unless: &["--far"],
    }),
    trust: None,
    // The first one exists on every Unix, so a test can really resolve it.
    by_hand: Some(&["/bin/sh", "test-agent --pick"]),
    snapshot: true,
    model: false,
    resume: false,
    saved: false,
    past_title: Some("Test agent"),
};

#[test]
fn a_made_up_agent_starts_as_a_worker_from_its_entry_alone() {
    let start = |id: &str, args: &[&str], permission| {
        let agent = ResolvedAgent {
            permission,
            command: "test".into(),
            program: "/opt/test-agent-cli".into(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            env: vec![],
            brief: AgentBrief::Argument,
            model_flag: Some("--model".into()),
        };
        let tools = reach::tools(id, &agent, Some("/cli")).unwrap_or_default();
        launch(agent, Some("m"), "do it", &tools).unwrap().argv[1..].join(" ")
    };
    let (full, auto, ask) = (
        AgentPermission::Full,
        AgentPermission::Auto,
        AgentPermission::Ask,
    );
    for (id, args, permission, want) in [
        (WORKER.id, &[][..], full, "--server=\"/cli\" --no-questions"),
        (WORKER.id, &[], auto, "--server=\"/cli\" --safe"),
        (WORKER.id, &[], ask, "--server=\"/cli\""),
        (WORKER.id, &["--ask"], full, "--server=\"/cli\" --ask"),
        (WORKER.id, &["policy"], auto, "--server=\"/cli\" policy"),
        (WORKER.id, &["--far"], full, "--no-questions --far"),
        ("custom-1", &[], full, "--no-questions"),
    ] {
        assert_eq!(
            start(id, args, permission),
            format!("{want} --model m do it")
        );
    }
}

#[test]
fn an_agent_and_a_program_are_declared_once() {
    for w in WORKERS {
        assert_eq!(WORKERS.iter().filter(|o| o.id == w.id).count(), 1);
        assert_eq!(WORKERS.iter().filter(|o| o.program == w.program).count(), 1);
    }
}
