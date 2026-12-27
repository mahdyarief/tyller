use super::*;
/// The member an approval is at, and what the loop over the batch keeps.
pub(in super::super) struct ApproveStep<'a> {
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
