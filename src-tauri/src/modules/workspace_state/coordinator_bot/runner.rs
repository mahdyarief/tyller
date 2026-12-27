use super::*;

pub(super) fn execute(
    _app: &AppHandle,
    _context: Context,
    _action: ChatAction,
) -> Result<ChatReply, String> {
    Err("coordinator runner unimplemented".into())
}
