//! What the leader of a part hears about it, always through its inbox.

use super::*;
use crate::modules::workspace_state::task_list::one_line;

const MAX_TOLD: usize = 1200;
/// What one inbox message takes.
const MAX_BYTES: usize = 2048;

/// Puts a message into the inbox of the leader. `about` names the run or the
/// part, so the leader is not woken for what it has settled.
pub(in super::super::super) fn tell(
    live: &mut HashMap<String, Live>,
    leader: &str,
    (about, request): (&str, &str),
    text: &str,
) {
    let Some(run) = live.get_mut(leader) else {
        return;
    };
    let text = one_line(text, MAX_TOLD);
    let text = text[..text.floor_char_boundary(MAX_BYTES)].trim();
    if let Err(error) = run
        .inbox
        .deliver("worker", leader, request, text, (None, None), None)
    {
        log::warn!("Could not tell a worker about its part: {}", error.code());
    }
    run.talk.news.add(about, request, text);
}

/// Hands the last report of a part to its leader.
pub(in super::super) fn pass_on(
    live: &mut HashMap<String, Live>,
    leader: Option<String>,
    run_id: &str,
    task: Option<u32>,
) {
    let Some(run) = live.get(run_id).filter(|r| r.report_state.is_some()) else {
        return;
    };
    if let Some(leader) = leader {
        let text = told(run_id, run, task);
        let request = format!("part/{run_id}/{}", run.task_revision);
        tell(live, &leader, (run_id, &request), &text);
    }
}

/// What a part reported. Its files are in its own checkout.
fn told(run_id: &str, run: &Live, task: Option<u32>) -> String {
    let number = task.map_or(String::new(), |n| format!("#{n} "));
    let state = run.report_state.as_deref().unwrap_or("progress");
    let place = run.talk.checkout.as_ref().map_or(String::new(), |c| {
        let branch = c.branch.as_ref();
        let branch = branch.map_or(String::new(), |b| format!(", branch {b}"));
        format!(" Its files: {}{branch}.", c.path)
    });
    let answer = match state {
        "question" if run.to_coordinator(true) => format!(
            " Answer it with task_send, id {run_id}, questionRevision {}.",
            run.task_revision
        ),
        "question" => " The owner has this question. Wait for the part.".to_owned(),
        _ => " Read the whole report with agent_status.".to_owned(),
    };
    let report = run.report.as_deref().unwrap_or_default();
    let head = format!("Part {number}by worker {} · {state}:", run.name);
    let room = MAX_TOLD.saturating_sub((head.len() + place.len() + answer.len() + 8).min(MAX_TOLD));
    format!("{head} {}{place}{answer}", one_line(report, room))
}

impl Workers {
    /// The owner declined these, so nobody starts them.
    pub(in super::super::super) fn tell_declined(&mut self, space: &str, declined: &[u32]) {
        for id in declined {
            let tasks = self.tasklists.tasks(space);
            let Some(task) = tasks.iter().find(|t| t.id == *id) else {
                continue;
            };
            let Some(leader) = leads(&self.live, tasks, task) else {
                continue;
            };
            let text = format!(
                "The owner declined to start a worker for part #{id} {}. Do not propose it again. \
                 Do it yourself if your task needs it, and say in your report what is left out.",
                task.title
            );
            let about = id.to_string();
            let request = format!("declined/{id}");
            tell(&mut self.live, &leader, (&about, &request), &text);
        }
    }
}
