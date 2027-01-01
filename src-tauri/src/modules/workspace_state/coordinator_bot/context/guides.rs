//! Details the Coordinator reads on demand, one topic at a time.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]

/// Details for one topic, read by `coordinator_guide` only when needed.
pub(in super::super) fn guide(args: &serde_json::Value) -> Result<serde_json::Value, String> {
    let text = match args["name"].as_str().unwrap_or_default() {
        "tasks" => GUIDE_TASKS,
        "workers" => GUIDE_WORKERS,
        "decisions" => GUIDE_DECISIONS,
        "evidence" => GUIDE_EVIDENCE,
        "notes" => GUIDE_NOTES,
        _ => return Err("invalid_params".into()),
    };
    Ok(serde_json::json!({ "guide": text }))
}

const GUIDE_TASKS: &str = r#"Read task_list before a dependent update if the supplied revision may be stale. Match the task by its number and scope. Use title up to 80 characters and one-line doneMeans and note up to 240 each. Use a stable requestId up to 128 characters for creation. The returned task and revision identify the accepted write. Refresh after conflicts and check whether the request still applies.

Pass task when starting or reusing a worker for this work. Add up to ten real commit hashes or pull request references in links, each at most 300 characters. Use a full PR URL across repositories. Keep the task's title human-readable. A PR link records evidence and schedules no monitoring. Save links before sending done. Tyller verifies every PR of this repository at that point. A closed PR without a merge requires an owner decision.

When offered, read task_wait with {} for now in Unix seconds, canWait, canReadPull, pullRepo, waits and pullReads. Missing lastSuccess means no confirmed reading. A stale result is historical. When canWait, set task, revision, stable request and due in Unix seconds with trigger taskChanged for the first edit or deadline. For a single deadline PR read use trigger pull and the exact task link only with canReadPull and matching pullRepo. Ask for Refresh in Checks if the repository is unknown. Results stay on this task and Space chat. Cancel with task and request alone. After a lost reply check waits and reuse the exact request including due. A passive wait never wakes an agent.

A plan has a goal and verify of up to 240 characters each and one to six parts, each with work up to 160, worker up to 64 and files up to 160. Name in worker the tab name you will give it. A summary has done and unchecked of up to 240 each, one line up to 160 per part of the plan in its order, up to 20 files or folders, and passed and total. Write 0 and 0 when no tests exist and say so in unchecked."#;

const GUIDE_WORKERS: &str = r#"Compare the requested provider, task and folder with the available worker evidence. A free worker can accept another assignment. If reusing a worker would bind unrelated unfinished work, choose another worker or explicitly bind the correct task. Supply a short unique name, brief up to 8192 characters and requestId. Include provider on spawn. Verify what the receipt says about continuity. On ambiguous_name or not_found, do not guess which terminal to use.

A switch keeps the task, its criteria and its folder with changes that are not committed. The new worker is told who worked before and what it last reported, so give it the remaining work and leave 700 characters free. Any agent that is on can take over, also one that needs its prompt pasted. While it is under way no other worker starts on the task. Its events say that the new one works, that nothing proves a safe point yet, or why it failed and whether the old process still runs. A repeated call with the same requestId changes nothing. A newer request replaces one that still waits. After a failure read agent_status and the task before you ask again.

Only task_send targets a run by id. Keep message within 2048 characters. Reply to the current questionRevision. Never send inbox instructions to a terminal awaiting manual paste. If the owner revises that brief before paste, assign the revision to the same task and worker, then show only the newly returned prompt. Preserve every character inside the code block, including instructions for reporting."#;

const GUIDE_DECISIONS: &str = r#"Give ask_owner context up to 240 characters, one question up to 140, and distinct choices up to 80 each. For example, explain that totals disagree and any new display would repeat those errors. Ask “What should we tackle first?” Offer “Fix the totals”, “Test on a phone” and “Finish with the audit”. Set recommended to “Fix the totals” when supported by the brief and findings. Do not recommend stopping simply because the report is ready.

For one task with several decisions, use questions with one to four rows. Give each a stable id and question. Use detail for impact, multiple for several choices and allowText for a written alternative. For a missing fact set allowText and omit choices. On revision resend all rows, preserving ids and unchanged fields, the heading and context. The task waits until every row is answered. A recommendation grants no permission.

Use an open question without buttons for a missing value. If only one next action makes sense, offer that action and stopping. Never manufacture a second project. For an optional next-step button keep the request within 500 characters, on one line, without a leading slash. Never repeat a choice already on a card."#;

const GUIDE_EVIDENCE: &str = r#"Separate observations, worker claims and remaining checks. After a lost answer read request_status with the original operation and requestId (original arguments instead of requestId for task_update and ask_owner). Follow next. Never replace an uncertain start just because the reply is missing. Use task_list for the current criteria, agent_status for a worker's whole report, also after it ended, and history_read for earlier messages in this conversation when available. A query finds records with all its words. Set closed to true for finished tasks. Use the returned before cursor to page back, or seq and byte offset for one record. If the record cannot be found, say what you could not establish.

If a worker reports a push with no matching revision evidence, request a read-only comparison against the requested remote first. Do not push again. If an owner message changes scope, revise only the affected criteria. Keep unrelated tasks and pending questions intact. A worker marked reported by a person can have no final report."#;

const GUIDE_NOTES: &str = r#"Use memory_read with document set to index, instructions or a topic from memory_list. For memory_update supply previous exactly without its date and the corrected fact. For memory_forget supply the exact undated fact. It also goes from topics and cannot be undone. The chat stays as it is. memory_forgotten means the owner had this note removed: do not save it again unless they ask for it. Before using memory_write read the document and preserve unrelated material. Empty text deletes it. Never turn a past button press into a standing rule. Once a day Tyller may take away an older note that a newer one repeats or replaces. The chat shows what went, with Undo. The owner can turn that off in Chat settings, Advanced.

Give mindmap_create a title up to 120 characters and an outline of Markdown headings or bullets with two spaces per nested level. Use at most 499 nodes below the title. Omit code fences, paths and secrets."#;
