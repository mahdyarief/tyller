use super::*;
use grant::VerifiedConnection;
use serde_json::Value;
use tyller_control_protocol::bot::Call;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(not(target_os = "linux"))]
pub(super) fn edit(_: &Context, _: u64, _: &PolicyEdit) -> Result<ChatReply, String> {
    Err("not available on this platform".into())
}
#[cfg(not(target_os = "linux"))]
pub(super) fn call(
    _: &AppHandle,
    _: &VerifiedConnection,
    _: &TurnKey,
    _: Call,
    _: &dyn Fn() -> bool,
) -> Result<Value, String> {
    Err("not available on this platform".into())
}

#[cfg(target_os = "linux")]
pub(super) use linux::{call, edit};

#[cfg(all(test, target_os = "linux"))]
pub(super) use linux::exercise_review;
