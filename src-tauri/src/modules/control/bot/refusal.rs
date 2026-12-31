//! What the Coordinator hears when Tyller refuses one of its calls: the reason and
//! the one thing that goes on from there. Raw host, path and process errors never pass.
use crate::modules::workspace_state::worker_host::{failed_code, FLOW_CODES};

/// Tyller writes the text after these codes for an agent.
const WRITTEN: [&str; 27] = [
    "list_too_large",
    "not_found",
    "name_in_use",
    "request_names_task",
    "worker_idle",
    "task_held",
    "wait_unnamed",
    "note_required",
    "question_missing",
    "steps_open",
    "criteria_changed",
    "criteria_not_saved",
    "incomplete_brief",
    "invalid_params",
    "model_not_allowed",
    "review_scope",
    "conflict",
    "prompt_too_large",
    "switch_needs_owner",
    "switch_no_worker",
    "switch_not_allowed",
    "switch_not_yours",
    "switch_refused",
    "switch_running",
    "task_closed",
    "unknown_agent",
    "worker_still_running",
];

fn explained(reason: &str) -> Option<&'static str> {
    Some(match reason {
        "replace_only" => "invalid_request:this tool only replaces an existing file",
        "mindmap_invalid" => "invalid_request:provide a short title and Markdown headings or nested bullets",
        "mindmap_limit" => "invalid_request:mind maps support 500 nodes and 100,000 characters including the title",
        "mindmap_duplicate" => "limit:only one mind map per turn",
        "mindmap_unavailable" => "not_granted:cannot create a mind map here. A writable local Space is required, SSH is unsupported.",
        "not granted" | "permission denied" | "permission_denied" => "not_granted:This turn may not do this, or it ended or its Space or sender changed. Do not repeat it in this turn. Tell the owner which step is left. Their next message starts a turn with current rights.",
        "owner_answer_pending" => "owner_answer_pending:The owner has not answered the question on this task. Nothing was done. Go on with this task after the answer.",
        "queue_full" => "queue_full:The task list or the approval queue is full. Nothing was done. Close finished tasks first, or let the owner decide the open proposals.",
        "invalid_parent" => "invalid_parent:The parent task is closed or not in this Space. Use an open task, or leave parentTask out.",
        "task_closed" => "task_closed:The owner closed this task, so it stays closed. When this request needs more work there, ask once with ask_owner and this task number.",
        "worker_running" => "worker_running:A worker still runs on this task. Wait for its report, or let the owner stop it.",
        "not_found" => "not_found:No such task, worker or record in this Space. Read task_list for the current ones.",
        "ambiguous_name" => "ambiguous_name:Two workers have this name. Read agent_list and use a name that only one has, or start a new worker under another name.",
        "question_pending" => "question_pending:A question of this worker is still open. Answer it with its current questionRevision.",
        "stale_context" => "stale_context:Something changed since you read it. Read task_list again, then send the call with the current revision.",
        "request_conflict" => "request_conflict:This requestId was used for another request. Send it with a new requestId.",
        "effect_uncertain" => "effect_uncertain:An earlier try of this call was cut off, so it may have worked. Read request_status with the same operation and requestId (original arguments for task_update and ask_owner), then task_list and agent_list. Do not replace a request whose effect is unknown.",
        "rate_limited" => "rate_limited:Too many calls in a short time. Nothing was done. Send it again later in this turn.",
        "github_unavailable" => "github_unavailable:Check task_wait with {} for local PR access and the Space repository. If unknown, use Refresh in Checks before scheduling.",
        "too_many_waits" => "too_many_waits:Read task_wait with {} to check current waits and their deadlines before scheduling more.",
        "too_many_reminders" => "too_many_reminders:Too many reminders are set. Cancel one with remindIn 0 first.",
        "unavailable" => "unavailable:Tyller could not read or save its data now. Read task_list to see whether anything changed, then try once more.",
        _ => return None,
    })
}

/// Never pass arbitrary host, path or process errors over MCP.
pub(super) fn public_error(reason: String) -> String {
    if let Some(text) = explained(&reason) {
        return text.into();
    }
    match reason.as_str() {
        "memory_invalid"
        | "memory_conflict"
        | "memory_forgotten"
        | "memory_secret"
        | "memory_review_required"
        | "memory_unavailable"
        | "invalid_params"
        | "invalid_request"
        | "direct actions are not available on this machine" => return reason,
        _ => {}
    }
    let head = reason.split(':').next().unwrap_or_default();
    if reason.starts_with("stale_context:{") && reason.len() < 4096
        || reason.len() > head.len() + 1
            && reason.len() < 4096
            && (WRITTEN.contains(&head) || FLOW_CODES.contains(&head))
    {
        return reason;
    }
    "failed:Tyller could not do this. Read task_list to see whether anything changed, then try once more. If it fails again, tell the owner that this step failed inside Tyller.".into()
}

/// One line for each refusal: the tool and a code, never a path, command or text.
pub(super) fn line(tool: &str, reason: &str) -> String {
    let known = tyller_control_protocol::bot::TOOLS;
    let tool = known.iter().find(|name| **name == tool);
    format!(
        "coordinator: refused tool={} code={}",
        tool.unwrap_or(&"unknown"),
        failed_code(reason)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tool_errors_explain_limits_without_echoing_private_paths() {
        assert!(public_error("github_unavailable".into()).contains("task_wait"));
        assert!(public_error("replace_only".into()).contains("only replaces an existing file"));
        assert!(public_error("mindmap_unavailable".into()).contains("SSH"));
        for raw in [
            "replace_only:/private/.env",
            "mindmap_invalid:private",
            "/private/a: No such file or directory (os error 2)",
        ] {
            let told = public_error(raw.into());
            assert!(told.starts_with("failed:") && !told.contains("private"));
        }
    }

    #[test]
    fn a_refusal_says_why_and_what_goes_on() {
        // These reached the Coordinator as "permission_denied" without a word more.
        for text in [
            "not_found:No matching worker. Propose one with agent_spawn.",
            "name_in_use:Nothing was started and no task failed: Oak is still open.",
            "worker_idle: this worker has reported and reads no messages now.",
            "task_held: pull request #12 was open when the owner last read it",
            "criteria_not_saved:{\"task\":14}",
            "incomplete_brief:{\"missing\":[\"doneMeans\"]}",
            "model_not_allowed:Nothing was started",
            "review_scope:This turn reviews only task #14.",
            "switch_not_allowed: Nothing was stopped. The owner approves every worker",
            "worker_still_running: Nothing was started. The old worker still runs",
        ] {
            assert_eq!(public_error(text.into()), text);
        }
        for code in FLOW_CODES {
            let text = format!("{code}: Nothing started. Save the plan first");
            assert_eq!(public_error(text.clone()), text);
        }
        for code in [
            "owner_answer_pending",
            "queue_full",
            "task_closed",
            "stale_context",
        ] {
            let told = public_error(code.into());
            let (head, text) = told.split_once(':').unwrap();
            assert!(head == code && text.len() > 20, "{told}");
        }
        assert!(public_error("not granted".into()).contains("next message"));
    }

    #[test]
    fn a_refusal_leaves_one_line_without_text_or_paths() {
        assert_eq!(
            line("agent_status", "not_found:No worker Oak"),
            "coordinator: refused tool=agent_status code=not_found"
        );
        assert_eq!(
            line("agent_assign", "not granted"),
            "coordinator: refused tool=agent_assign code=not_granted"
        );
        assert_eq!(
            line("/bin/sh -c x", "/private/key: gone"),
            "coordinator: refused tool=unknown code=other"
        );
    }
}
