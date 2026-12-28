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
        Some("claude --resume abc-123")
    );
}
