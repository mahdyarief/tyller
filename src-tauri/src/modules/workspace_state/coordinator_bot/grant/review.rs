use super::*;
pub(super) fn restrict(
    identity: &VerifiedConnection,
    tool: ReadTool,
    args: &Value,
) -> Result<Option<(u32, String)>, String> {
    let review = identity
        .entries
        .lock()
        .map_err(|_| DENIED)?
        .0
        .get(&identity.key.space.id)
        .filter(|e| identity.matches(e))
        .ok_or(DENIED)?
        .grant
        .review
        .clone();
    if let Some((task, run)) = &review {
        let valid = match tool {
            ReadTool::TaskList => true,
            ReadTool::TaskSend => args["id"] == *run,
            ReadTool::TaskUpdate => {
                args["task"] == *task
                    && args.get("title").is_none()
                    && args.get("doneMeans").is_none()
                    && matches!(args["status"].as_str(), Some("done" | "needs_you"))
            }
            ReadTool::AgentSpawn => args["task"] == *task && args["newWorker"] == true,
            _ => false,
        };
        if !valid {
            return Err(DENIED.into());
        }
    }
    Ok(review)
}
