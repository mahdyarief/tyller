//! What the chat needs from the app. The tests stand in for it here.
use super::*;
use crate::modules::workspace_state::worker_host::next_move::Open;

pub(super) trait Host: Send + Sync {
    fn answer(&self, _: &Context, _: &TaskAnswer, _: Prepare) -> Result<(), String> {
        Err(STALE.into())
    }
    fn comment(&self, _: &Context, _: &TaskComment, _: Prepare) -> Result<(), String> {
        Err(STALE.into())
    }
    fn comment_ended(&self, _: &Context, _: &Ended) -> Result<(), String> {
        Err(STALE.into())
    }
    fn track(&self, _: &Context, _: &str, _: &str, _named: &[u64]) -> Result<u32, String> {
        Err(STALE.into())
    }
    /// Every open task with what moves it next, from the full records.
    fn open_work(&self, _: &Context) -> Result<Vec<Open>, String> {
        Err(STALE.into())
    }
    /// Asks the owner how a task goes on that nobody moves.
    fn ask_next(&self, _: &Context, _task: (u32, u64), _question: &str) -> Result<(), String> {
        Err(STALE.into())
    }
    /// The tasks that wait for the turn limit, and when each goes on in Unix seconds.
    fn wait_for_turns(&self, _: &Context, _: &[(u32, u64)]) {}
    fn terminal(&self, _: &Context) -> bool {
        false
    }
    fn wait_access(&self, c: &Context, engine: ChatEngine, _action: &ChatAction) -> bool {
        self.terminal(c) || self.policy(c, engine).is_ok_and(|p| !p.full)
    }
    fn available(&self, engine: ChatEngine) -> bool;
    fn catalog(&self) -> Vec<ChatEngine>;
    fn bridge_available(&self) -> bool {
        true
    }
    fn installed(&self, _c: &Context, engine: ChatEngine) -> bool {
        self.available(engine)
    }
    fn ready(&self, c: &Context, engine: ChatEngine) -> bool {
        self.installed(c, engine)
            && (self.bridge_available() || self.policy(c, engine).is_ok_and(|p| !p.mcp))
    }
    fn cli_only(&self, _engine: ChatEngine) -> bool {
        false
    }
    fn policy(&self, c: &Context, engine: ChatEngine) -> Result<context::Policy, String>;
    fn work(&self, c: &Context) -> Result<context::Work, String>;
    fn worker_models(&self, _: &Context) -> serde_json::Value {
        serde_json::Value::Null
    }
    fn warm_models(&self, _: &Context) {}
    fn notes(&self, c: &Context) -> Result<String, String>;
    fn current(&self, c: &Context, action: &ChatAction) -> bool;
    fn begin(&self, _job: &Job) -> Result<(), String> {
        Ok(())
    }
    fn start(&self, job: &Job) -> Result<Box<dyn Stream>, String>;
    fn revoke(&self, key: &TurnKey) -> Result<(), String>;
    fn notify(&self, space: &SpaceKey, change: &ChatChanged);
    /// The turn thread of this Space has ended, also after an error.
    fn settled(&self, _: &SpaceKey) {}
}
