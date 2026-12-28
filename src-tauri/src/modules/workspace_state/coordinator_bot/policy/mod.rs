use super::*;
#[cfg(unix)]
use grant::VerifiedConnection;
#[cfg(unix)]
use serde_json::Value;
use tyller_control_protocol::bot;
#[cfg(unix)]
use tyller_control_protocol::bot::Call;

#[cfg(target_os = "linux")]
mod linux;

pub(super) const UNAVAILABLE: &str = "direct actions are not available on this machine";

#[cfg(target_os = "linux")]
pub(super) fn capability() -> Result<(), &'static str> {
    // Probe once per host process. Do not start helpers on every snapshot or under
    // the bridge registry lock. Every actual launch still uses the full sandbox.
    static STATUS: std::sync::OnceLock<Result<(), &'static str>> = std::sync::OnceLock::new();
    *STATUS.get_or_init(linux::probe)
}

#[cfg(not(target_os = "linux"))]
pub(super) fn capability() -> Result<(), &'static str> {
    Err("This platform does not support the required Linux isolation.")
}

fn offered(available: bool) -> impl Iterator<Item = &'static str> {
    bot::TOOLS
        .iter()
        .copied()
        .filter(move |name| available || !bot::DIRECT.contains(name))
}

#[cfg(unix)]
pub(super) fn bridge_tools() -> impl Iterator<Item = &'static str> {
    tools()
}

pub(super) fn tools() -> impl Iterator<Item = &'static str> {
    offered(capability().is_ok())
}

fn unavailable(edit: &PolicyEdit, reason: &str) -> Result<ChatReply, String> {
    if matches!(edit, PolicyEdit::List {}) {
        Ok(ChatReply::Policy {
            rows: vec![],
            unavailable: Some(format!("{UNAVAILABLE}. {reason}")),
        })
    } else {
        Err(UNAVAILABLE.into())
    }
}

pub(super) fn edit(c: &Context, generation: u64, edit: &PolicyEdit) -> Result<ChatReply, String> {
    match capability() {
        Err(reason) => unavailable(edit, reason),
        #[cfg(target_os = "linux")]
        Ok(()) => linux::edit(c, generation, edit),
        #[cfg(not(target_os = "linux"))]
        Ok(()) => {
            let _ = (c, generation);
            Err(UNAVAILABLE.into())
        }
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(super) fn call(
    _: &AppHandle,
    _: &VerifiedConnection,
    _: &TurnKey,
    _: Call,
    _: &dyn Fn() -> bool,
) -> Result<Value, String> {
    Err(UNAVAILABLE.into())
}

#[cfg(target_os = "linux")]
pub(in super::super) use linux::pending_actions;
#[cfg(target_os = "linux")]
pub(super) use linux::{call, cancel_reviews};
#[cfg(not(target_os = "linux"))]
pub(in super::super) fn pending_actions(_: &str, _: u64) -> usize {
    0
}

#[cfg(all(test, target_os = "linux"))]
pub(super) use linux::{exercise_read, exercise_review};

#[cfg(test)]
pub(super) fn assert_disabled(reason: &str) {
    let ChatReply::Policy {
        rows,
        unavailable: Some(message),
    } = unavailable(&PolicyEdit::List {}, reason).unwrap()
    else {
        panic!()
    };
    assert!(rows.is_empty() && message.contains(UNAVAILABLE) && message.contains(reason));
    assert_eq!(
        unavailable(
            &PolicyEdit::Files {
                path: ".".into(),
                minutes: 1
            },
            reason
        )
        .unwrap_err(),
        UNAVAILABLE
    );
    assert!(offered(false).all(|name| !bot::DIRECT.contains(&name)));
    assert!(offered(false).any(|name| name == "task_list"));
}

#[test]
fn capability_controls_only_direct_tools() {
    #[cfg(unix)]
    assert!(!bridge_tools().any(|tool| tool == "agent_wait"));
    assert_disabled("Sandbox unavailable");
    let ready = capability().is_ok();
    for name in bot::TOOLS {
        assert_eq!(
            tools().any(|tool| tool == *name),
            ready || !bot::DIRECT.contains(name)
        );
    }
    #[cfg(not(target_os = "linux"))]
    assert!(!ready);
}
