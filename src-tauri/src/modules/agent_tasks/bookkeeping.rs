use super::validate::{consider_prune, PruneKind};
use super::*;

impl Registry {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    pub(super) fn take_seq(&mut self) -> Result<u64, RegistryError> {
        let next = self
            .next_seq
            .checked_add(1)
            .ok_or(RegistryError::Capacity)?;
        self.next_seq = next;
        Ok(next)
    }

    pub(super) fn record_count(&self) -> usize {
        self.batches.len() + self.approvals.len() + self.runs.len()
    }

    fn scope_has_records(&self, key: &ScopeKey) -> bool {
        self.batches.values().any(|batch| &batch.scope == key)
            || self
                .approvals
                .values()
                .any(|approval| &approval.scope == key)
            || self.runs.values().any(|run| &run.scope == key)
    }

    fn ensure_space(&mut self, key: &ScopeKey) -> Result<(), RegistryError> {
        if self.spaces.contains_key(key) {
            return Ok(());
        }
        if self.spaces.len() >= MAX_SPACES {
            loop {
                let removable = {
                    let mut found = None;
                    for existing in self.spaces.keys() {
                        if !self.scope_has_records(existing) {
                            found = Some(existing.clone());
                            break;
                        }
                    }
                    found
                };
                if let Some(existing) = removable {
                    self.spaces.remove(&existing);
                    if self.spaces.len() < MAX_SPACES {
                        break;
                    }
                } else if self.prune_one_terminal() {
                    continue;
                } else {
                    return Err(RegistryError::Capacity);
                }
            }
        }
        self.spaces.insert(key.clone(), ());
        Ok(())
    }

    pub(super) fn sync_scope(&mut self, view: &HostView<'_>) -> Result<ScopeKey, RegistryError> {
        SpaceScope::new(
            &view.scope.host_id,
            &view.scope.space_id,
            &view.scope.session_id,
        )?;
        let key = view.scope.key();
        self.ensure_space(&key)?;

        let approval_ids: Vec<String> = self
            .approvals
            .iter()
            .filter(|(_, approval)| approval.scope == key)
            .filter(|(_, approval)| {
                matches!(
                    approval.state,
                    ApprovalStatus::Pending | ApprovalStatus::Allowed | ApprovalStatus::Consumed
                )
            })
            .filter(|(_, approval)| {
                !view.enabled
                    || approval.activation_epoch != view.activation_epoch
                    || view.now_ms > approval.deadline_ms
            })
            .map(|(id, _)| id.clone())
            .collect();
        for approval_id in approval_ids {
            let (target, expired) = {
                let approval = self
                    .approvals
                    .get(&approval_id)
                    .ok_or(RegistryError::ApprovalNotFound)?;
                (approval.target.clone(), view.now_ms > approval.deadline_ms)
            };
            if let Some(approval) = self.approvals.get_mut(&approval_id) {
                approval.state = if expired {
                    ApprovalStatus::Expired
                } else {
                    ApprovalStatus::Cancelled
                };
            }
            match &target {
                ApprovalTarget::Batch(batch_id) => self.cancel_reserved_members(batch_id),
                #[cfg(test)]
                ApprovalTarget::Run { .. } => {}
            }
        }

        let batch_ids: Vec<String> = self
            .batches
            .iter()
            .filter(|(_, batch)| {
                batch.scope == key
                    && (!view.enabled || batch.activation_epoch != view.activation_epoch)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for batch_id in batch_ids {
            self.cancel_reserved_members(&batch_id);
        }
        Ok(key)
    }

    /// Host calls this when preference or epoch changes so OFF cancels
    /// unstarted members immediately, even before another action runs.
    pub fn observe_control(&mut self, view: &HostView<'_>) -> Result<(), RegistryError> {
        self.sync_scope(view)?;
        Ok(())
    }

    pub fn approval_expired(&self, approval_id: &str) -> bool {
        self.approvals
            .get(approval_id)
            .is_some_and(|approval| approval.state == ApprovalStatus::Expired)
    }

    /// Gives back every name and slot of a batch that got no terminal. The
    /// host starts a member under one lock, so one that is still starting here
    /// was refused on the way.
    pub fn abandon_batch(&mut self, batch_id: &str) {
        self.cancel_reserved_members(batch_id);
        if let Some(batch) = self.batches.get_mut(batch_id) {
            for member in &mut batch.members {
                if member.state == MemberStatus::Starting {
                    member.state = MemberStatus::Failed;
                }
            }
        }
    }

    pub(super) fn cancel_reserved_members(&mut self, batch_id: &str) {
        if let Some(batch) = self.batches.get_mut(batch_id) {
            for member in &mut batch.members {
                if member.state == MemberStatus::Reserved {
                    member.state = MemberStatus::Cancelled;
                }
            }
        }
    }

    pub(super) fn set_member_state(
        &mut self,
        batch_id: &str,
        member_id: &str,
        state: MemberStatus,
    ) {
        if let Some(batch) = self.batches.get_mut(batch_id) {
            if let Some(member) = batch.members.iter_mut().find(|m| m.id == member_id) {
                member.state = state;
            }
        }
    }

    pub(super) fn active_slots(&self, scope: &ScopeKey) -> usize {
        let mut count = 0;
        for batch in self.batches.values() {
            if &batch.scope != scope {
                continue;
            }
            for member in &batch.members {
                if matches!(
                    member.state,
                    MemberStatus::Reserved | MemberStatus::Starting | MemberStatus::Unknown
                ) {
                    count += 1;
                }
            }
        }
        for run in self.runs.values() {
            if &run.scope == scope && run.slot_held {
                count += 1;
            }
        }
        count
    }

    pub(super) fn holds_slot(&self, scope: &ScopeKey, run_id: &str) -> bool {
        self.runs
            .get(run_id)
            .is_some_and(|run| &run.scope == scope && run.slot_held)
    }

    pub(super) fn tab_name_in_use(
        &self,
        scope: &ScopeKey,
        tab_name: &str,
        except: Option<&str>,
    ) -> bool {
        for batch in self.batches.values() {
            if &batch.scope != scope {
                continue;
            }
            if batch.members.iter().any(|member| {
                member.tab_name == tab_name
                    && matches!(
                        member.state,
                        MemberStatus::Reserved | MemberStatus::Starting | MemberStatus::Unknown
                    )
            }) {
                return true;
            }
        }
        self.runs.iter().any(|(id, run)| {
            &run.scope == scope
                && run.slot_held
                && run.tab_name == tab_name
                && except != Some(id.as_str())
        })
    }

    #[cfg(test)]
    fn run_has_open_followup(&self, run_id: &str) -> bool {
        self.approvals.values().any(|approval| {
            matches!(&approval.target, ApprovalTarget::Run(id) if id == run_id)
                && matches!(
                    approval.state,
                    ApprovalStatus::Pending | ApprovalStatus::Allowed
                )
        })
    }

    pub(super) fn ensure_record_capacity(&mut self, extra: usize) -> Result<(), RegistryError> {
        while self.record_count() + extra > MAX_RECORDS {
            if !self.prune_one_terminal() {
                return Err(RegistryError::Capacity);
            }
        }
        Ok(())
    }

    pub(super) fn ensure_idempotency_capacity(&mut self) -> Result<(), RegistryError> {
        while self.idempotency.len() >= MAX_IDEMPOTENCY_RECORDS {
            if !self.prune_one_terminal() {
                return Err(RegistryError::Capacity);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn ensure_followup_capacity(&mut self) -> Result<(), RegistryError> {
        while self.followup_idempotency.len() >= MAX_IDEMPOTENCY_RECORDS {
            let candidate = self
                .followup_idempotency
                .iter()
                .filter(
                    |(_, record)| match self.approvals.get(&record.approval_id) {
                        Some(approval) => !matches!(
                            approval.state,
                            ApprovalStatus::Pending | ApprovalStatus::Allowed
                        ),
                        None => true,
                    },
                )
                .min_by_key(|(_, record)| record.seq)
                .map(|(key, _)| key.clone());
            match candidate {
                Some(key) => {
                    self.followup_idempotency.remove(&key);
                }
                None => return Err(RegistryError::Capacity),
            }
        }
        Ok(())
    }

    fn prune_one_terminal(&mut self) -> bool {
        let mut best: Option<(u64, PruneKind)> = None;
        for (id, run) in &self.runs {
            if run.slot_held {
                continue;
            }
            #[cfg(test)]
            if self.run_has_open_followup(id) {
                continue;
            }
            consider_prune(&mut best, (run.seq, PruneKind::Run(id.clone())));
        }
        for (id, batch) in &self.batches {
            let members_done = batch.members.iter().all(|member| {
                matches!(
                    member.state,
                    MemberStatus::Started | MemberStatus::Failed | MemberStatus::Cancelled
                )
            });
            if !members_done {
                continue;
            }
            let approval_done = match self.approvals.get(&batch.approval_id) {
                Some(approval) => matches!(
                    approval.state,
                    ApprovalStatus::Consumed
                        | ApprovalStatus::Denied
                        | ApprovalStatus::Cancelled
                        | ApprovalStatus::Expired
                ),
                None => true,
            };
            if approval_done {
                consider_prune(&mut best, (batch.seq, PruneKind::Batch(id.clone())));
            }
        }
        #[cfg(test)]
        for (id, approval) in &self.approvals {
            if !matches!(
                approval.state,
                ApprovalStatus::Denied
                    | ApprovalStatus::Expired
                    | ApprovalStatus::Cancelled
                    | ApprovalStatus::Consumed
            ) {
                continue;
            }
            if matches!(approval.target, ApprovalTarget::Batch(_)) {
                continue;
            }
            consider_prune(
                &mut best,
                (approval.seq, PruneKind::RunApproval(id.clone())),
            );
        }
        let Some((_, kind)) = best else {
            return false;
        };
        match kind {
            PruneKind::Run(id) => {
                self.runs.remove(&id);
            }
            PruneKind::Batch(id) => {
                if let Some(batch) = self.batches.remove(&id) {
                    self.approvals.remove(&batch.approval_id);
                    self.idempotency.retain(|_, record| record.batch_id != id);
                }
            }
            #[cfg(test)]
            PruneKind::RunApproval(id) => {
                self.approvals.remove(&id);
                self.followup_idempotency
                    .retain(|_, record| record.approval_id != id);
            }
        }
        true
    }
}
