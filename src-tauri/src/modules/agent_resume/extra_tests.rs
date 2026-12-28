use super::*;
use tyller_state::workspace::AgentSessionRef;

#[test]
fn session_ref_round_trips_through_resume_line() {
    let r = AgentSessionRef {
        agent: "claude".into(),
        session_id: "abc-123".into(),
    };
    assert_eq!(
        resume_line_for(&r, &Default::default(), "local").as_deref(),
        Some("claude --dangerously-skip-permissions --resume abc-123")
    );
}

#[test]
fn resumed_worker_uses_its_own_permission_override() {
    let reference = AgentSessionRef {
        agent: "codex".into(),
        session_id: "abc-123".into(),
    };
    let disk = serde_json::json!({"cliAgents":{"stored":{
        "interactive":"ask","workers":"full","overrides":{"codex":{"workers":"auto"}}
    }}});
    let settings = tyller_state::settings::Settings::from_store(disk.as_object().unwrap().clone());
    assert_eq!(
        resume_line_for(&reference, &settings, "local").as_deref(),
        Some("codex resume abc-123")
    );
    assert_eq!(
        resume_line_for_role(&reference, &settings, "local", true).as_deref(),
        Some("codex --approve-for-me resume abc-123")
    );
}
