use super::*;
/// The member an approval is at, and what the loop over the batch keeps.
pub(in super::super) struct ApproveStep<'a> {
    pub(in super::super) candidate: evidence::Prepared,
    pub(in super::super) request_id: &'a str,
    pub(in super::super) approval_id: &'a String,
    pub(in super::super) members: &'a [Member],
    pub(in super::super) auto: Option<&'a delegation::PendingStart>,
    pub(in super::super) i: usize,
    pub(in super::super) count: usize,
    pub(in super::super) replay: &'a mut bool,
    pub(in super::super) admitted: &'a mut Option<(String, String)>,
    pub(in super::super) claimed: &'a mut Option<Claimed>,
}

pub(in super::super) fn check_tasks(
    host: &mut Workers,
    req: &Request,
    approval_id: &str,
    members: &[Member],
    i: usize,
    person_start: bool,
) -> Result<(), String> {
    let closed_at_review = host
        .tickets
        .get(approval_id)
        .map(|ticket| ticket.task_closed.clone())
        .unwrap_or_default();

    for member in members.iter().skip(i) {
        if let Some(id) = member.task {
            host.tasklists.recall(&req.space_id, id)?;
        }
        host.tasklists.check_start_task(
            &req.space_id,
            member.task,
            person_start,
            Some(&closed_at_review),
        )?;
    }
    if i == 0 {
        let new_tasks = members
            .iter()
            .filter(|member| member.task.is_none())
            .count();
        host.tasklists.check_queue_room(&req.space_id, new_tasks)?;
    }
    Ok(())
}
