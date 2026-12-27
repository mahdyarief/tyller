use super::validate::validate_request;
use super::*;

impl Registry {
    /// Atomically reserves up to four worker slots in one Space. The whole
    /// batch is rejected if any rule fails; ids and attempt ids are assigned
    /// before any host side effect and a retry with the same key and
    /// fingerprint returns the stored reservation without duplicating slots.
    pub fn reserve_batch(
        &mut self,
        view: &HostView<'_>,
        request: ReserveRequest,
    ) -> Result<ReservedBatch, RegistryError> {
        let key = self.sync_scope(view)?;
        if !view.enabled {
            return Err(RegistryError::OrchestrationOff);
        }
        if !view.permissions.allows(Permission::Assign) {
            return Err(RegistryError::MissingPermission);
        }
        validate_request(&request, view.now_ms)?;

        let idem_key = (key.clone(), request.idempotency_key.clone());
        let existing = self
            .idempotency
            .get(&idem_key)
            .map(|record| (record.fingerprint.clone(), record.batch_id.clone()));
        if let Some((fingerprint, batch_id)) = existing {
            if fingerprint != request.fingerprint {
                return Err(RegistryError::IdempotencyConflict);
            }
            match self.batches.get(&batch_id) {
                Some(batch) => {
                    if batch
                        .members
                        .iter()
                        .any(|member| member.state == MemberStatus::Unknown)
                    {
                        return Err(RegistryError::IdempotencyUnknown);
                    }
                    let approval = self
                        .approvals
                        .get(&batch.approval_id)
                        .ok_or(RegistryError::ApprovalNotFound)?;
                    if approval.session_id != view.scope.session_id {
                        return Err(RegistryError::SessionMismatch);
                    }
                    if batch.activation_epoch != view.activation_epoch {
                        return Err(RegistryError::StaleContext);
                    }
                    if view.now_ms > approval.deadline_ms
                        || approval.state == ApprovalStatus::Expired
                    {
                        return Err(RegistryError::ApprovalExpired);
                    }
                    match approval.state {
                        ApprovalStatus::Denied => return Err(RegistryError::ApprovalDenied),
                        ApprovalStatus::Cancelled => return Err(RegistryError::Cancelled),
                        _ => {}
                    }
                    return Ok(batch.reserved_snapshot());
                }
                None => {
                    self.idempotency.remove(&idem_key);
                }
            }
        }

        for spec in &request.members {
            if self.tab_name_in_use(&key, &spec.tab_name, spec.replaces.as_deref()) {
                return Err(RegistryError::AmbiguousTab);
            }
        }
        let freed: BTreeSet<&str> = request
            .members
            .iter()
            .filter_map(|spec| spec.replaces.as_deref())
            .filter(|run| self.holds_slot(&key, run))
            .collect();
        if self.active_slots(&key) + request.members.len() - freed.len()
            > MAX_ACTIVE_WORKERS_PER_SPACE
        {
            return Err(RegistryError::SlotLimit);
        }
        self.ensure_record_capacity(2)?;
        self.ensure_idempotency_capacity()?;

        let batch_seq = self.take_seq()?;
        let approval_seq = self.take_seq()?;
        let mut members = Vec::with_capacity(request.members.len());
        for spec in &request.members {
            let member_seq = self.take_seq()?;
            let task_seq = self.take_seq()?;
            let attempt_seq = self.take_seq()?;
            // Worker references survive host restarts in the task list and
            // chat journal. A process-local sequence alone can alias old work.
            let run_seq = self.take_seq()?;
            let mut nonce = [0; 8];
            getrandom::fill(&mut nonce).map_err(|_| RegistryError::Capacity)?;
            members.push(Member {
                id: format!("member-{member_seq}"),
                tab_name: spec.tab_name.clone(),
                provider: spec.provider.clone(),
                fingerprint: spec.fingerprint.clone(),
                task_id: format!("task-{task_seq}"),
                attempt_id: format!("attempt-{attempt_seq}"),
                run_id: format!("run-{run_seq}-{:016x}", u64::from_be_bytes(nonce)),
                state: MemberStatus::Reserved,
            });
        }
        let batch_id = format!("batch-{batch_seq}");
        let approval_id = format!("approval-{approval_seq}");
        let batch = Batch {
            id: batch_id.clone(),
            scope: key.clone(),
            approval_id: approval_id.clone(),
            activation_epoch: view.activation_epoch,
            members,
            seq: batch_seq,
        };
        let snapshot = batch.reserved_snapshot();
        let approval = Approval {
            scope: key.clone(),
            session_id: view.scope.session_id.clone(),
            deadline_ms: request.deadline_ms,
            activation_epoch: view.activation_epoch,
            #[cfg(test)]
            fingerprint: request.fingerprint.clone(),
            target: ApprovalTarget::Batch(batch_id.clone()),
            state: ApprovalStatus::Pending,
            #[cfg(test)]
            seq: approval_seq,
        };
        self.batches.insert(batch_id.clone(), batch);
        self.approvals.insert(approval_id, approval);
        self.idempotency.insert(
            idem_key,
            IdempotencyRecord {
                fingerprint: request.fingerprint,
                batch_id,
            },
        );
        Ok(snapshot)
    }

    /// User confirmation happens once: only the requesting session may decide,
    /// within the deadline and activation epoch, and a decided approval moves
    /// out of `Pending` permanently.
    pub fn decide_approval(
        &mut self,
        view: &HostView<'_>,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<ApprovalOutcome, RegistryError> {
        let key = self.sync_scope(view)?;
        if !view.permissions.allows(Permission::Approve) {
            return Err(RegistryError::MissingPermission);
        }
        let (scope, session_id, epoch, deadline, state, target) =
            match self.approvals.get(approval_id) {
                Some(approval) => (
                    approval.scope.clone(),
                    approval.session_id.clone(),
                    approval.activation_epoch,
                    approval.deadline_ms,
                    approval.state,
                    approval.target.clone(),
                ),
                None => return Err(RegistryError::ApprovalNotFound),
            };
        if scope != key {
            return Err(RegistryError::CrossScope);
        }
        if session_id != view.scope.session_id {
            return Err(RegistryError::SessionMismatch);
        }
        if epoch != view.activation_epoch {
            return Err(RegistryError::StaleContext);
        }
        if view.now_ms > deadline {
            if let Some(approval) = self.approvals.get_mut(approval_id) {
                approval.state = ApprovalStatus::Expired;
            }
            match &target {
                ApprovalTarget::Batch(batch_id) => self.cancel_reserved_members(batch_id),
                #[cfg(test)]
                ApprovalTarget::Run { .. } => {}
            }
            return Err(RegistryError::ApprovalExpired);
        }
        match state {
            ApprovalStatus::Pending => {}
            ApprovalStatus::Cancelled | ApprovalStatus::Expired => {
                return Err(RegistryError::ApprovalExpired)
            }
            ApprovalStatus::Denied | ApprovalStatus::Allowed | ApprovalStatus::Consumed => {
                return Err(RegistryError::ApprovalNotPending)
            }
        }
        let next = match decision {
            ApprovalDecision::Allow => ApprovalStatus::Allowed,
            ApprovalDecision::Deny => ApprovalStatus::Denied,
        };
        if let Some(approval) = self.approvals.get_mut(approval_id) {
            approval.state = next;
        }
        if decision == ApprovalDecision::Deny {
            match &target {
                ApprovalTarget::Batch(batch_id) => self.cancel_reserved_members(batch_id),
                #[cfg(test)]
                ApprovalTarget::Run { .. } => {}
            }
        }
        Ok(ApprovalOutcome {
            approval_id: approval_id.to_owned(),
            status: next,
        })
    }

    /// Host re-checks permission and epoch per member before starting a spawn.
    /// The recheck callback lets the host revalidate member-specific state
    /// under its lock; a denial cancels only that unstarted member.
    pub fn begin_member(
        &mut self,
        view: &HostView<'_>,
        batch_id: &str,
        member_id: &str,
        recheck: impl FnOnce(&ReservedMember) -> bool,
    ) -> Result<MemberStart, RegistryError> {
        let key = self.sync_scope(view)?;
        if !view.permissions.allows(Permission::Assign) {
            return Err(RegistryError::MissingPermission);
        }
        let (scope, batch_epoch, approval_id, member) = {
            let batch = self
                .batches
                .get(batch_id)
                .ok_or(RegistryError::BatchNotFound)?;
            let member = batch
                .members
                .iter()
                .find(|member| member.id == member_id)
                .ok_or(RegistryError::InvalidParams)?;
            (
                batch.scope.clone(),
                batch.activation_epoch,
                batch.approval_id.clone(),
                member.snapshot(),
            )
        };
        if scope != key {
            return Err(RegistryError::CrossScope);
        }
        if !view.enabled {
            return Err(RegistryError::OrchestrationOff);
        }
        if batch_epoch != view.activation_epoch {
            return Err(RegistryError::StaleContext);
        }
        let (a_scope, a_epoch, a_state, a_deadline, a_target) =
            match self.approvals.get(&approval_id) {
                Some(approval) => (
                    approval.scope.clone(),
                    approval.activation_epoch,
                    approval.state,
                    approval.deadline_ms,
                    approval.target.clone(),
                ),
                None => return Err(RegistryError::ApprovalNotFound),
            };
        if a_scope != key {
            return Err(RegistryError::CrossScope);
        }
        if a_target != ApprovalTarget::Batch(batch_id.to_owned()) {
            return Err(RegistryError::InvalidParams);
        }
        if a_epoch != view.activation_epoch {
            return Err(RegistryError::StaleContext);
        }
        match a_state {
            ApprovalStatus::Allowed | ApprovalStatus::Consumed => {}
            ApprovalStatus::Pending => return Err(RegistryError::ApprovalRequired),
            ApprovalStatus::Denied => return Err(RegistryError::ApprovalDenied),
            ApprovalStatus::Cancelled | ApprovalStatus::Expired => {
                return Err(RegistryError::ApprovalExpired)
            }
        }
        if view.now_ms > a_deadline {
            if let Some(approval) = self.approvals.get_mut(&approval_id) {
                approval.state = ApprovalStatus::Expired;
            }
            self.cancel_reserved_members(batch_id);
            return Err(RegistryError::ApprovalExpired);
        }
        if member.status == MemberStatus::Cancelled {
            return Err(RegistryError::Cancelled);
        }
        if member.status != MemberStatus::Reserved {
            return Err(RegistryError::MemberNotReserved);
        }
        if !recheck(&member) {
            self.set_member_state(batch_id, member_id, MemberStatus::Cancelled);
            return Err(RegistryError::Cancelled);
        }
        if a_state == ApprovalStatus::Allowed {
            if let Some(approval) = self.approvals.get_mut(&approval_id) {
                approval.state = ApprovalStatus::Consumed;
            }
        }
        self.set_member_state(batch_id, member_id, MemberStatus::Starting);
        Ok(MemberStart {
            batch_id: batch_id.to_owned(),
            member_id: member_id.to_owned(),
            tab_name: member.tab_name,
            provider: member.provider,
            task_id: member.task_id,
            attempt_id: member.attempt_id,
            run_id: member.run_id,
            activation_epoch: batch_epoch,
        })
    }

    /// Records the spawn outcome for a member that was started. This stays
    /// allowed after OFF or an epoch change so an in-flight spawn is never
    /// lost; an `Unknown` outcome holds the slot and blocks automatic retry.
    pub fn finish_spawn(
        &mut self,
        view: &HostView<'_>,
        batch_id: &str,
        member_id: &str,
        outcome: SpawnOutcome,
    ) -> Result<SpawnRecord, RegistryError> {
        let key = view.scope.key();
        let (scope, state) = {
            let batch = self
                .batches
                .get(batch_id)
                .ok_or(RegistryError::BatchNotFound)?;
            let member = batch
                .members
                .iter()
                .find(|member| member.id == member_id)
                .ok_or(RegistryError::InvalidParams)?;
            (batch.scope.clone(), member.state)
        };
        if scope != key {
            return Err(RegistryError::CrossScope);
        }
        if state != MemberStatus::Starting {
            return Err(RegistryError::MemberNotStarting);
        }
        self.apply_spawn_outcome(&key, batch_id, member_id, outcome)
    }

    /// Reconciles a member whose earlier spawn result was `Unknown` against
    /// the host PTY identity. Only `Unknown` members can be reconciled.
    #[cfg(test)]
    pub fn reconcile_spawn(
        &mut self,
        view: &HostView<'_>,
        batch_id: &str,
        member_id: &str,
        outcome: SpawnOutcome,
    ) -> Result<SpawnRecord, RegistryError> {
        let key = view.scope.key();
        let (scope, state) = {
            let batch = self
                .batches
                .get(batch_id)
                .ok_or(RegistryError::BatchNotFound)?;
            let member = batch
                .members
                .iter()
                .find(|member| member.id == member_id)
                .ok_or(RegistryError::InvalidParams)?;
            (batch.scope.clone(), member.state)
        };
        if scope != key {
            return Err(RegistryError::CrossScope);
        }
        if state != MemberStatus::Unknown {
            return Err(RegistryError::MemberNotStarting);
        }
        self.apply_spawn_outcome(&key, batch_id, member_id, outcome)
    }

    fn apply_spawn_outcome(
        &mut self,
        key: &ScopeKey,
        batch_id: &str,
        member_id: &str,
        outcome: SpawnOutcome,
    ) -> Result<SpawnRecord, RegistryError> {
        let (scope, run_id, attempt_id, task_id, tab_name) = {
            let batch = self
                .batches
                .get(batch_id)
                .ok_or(RegistryError::BatchNotFound)?;
            if &batch.scope != key {
                return Err(RegistryError::CrossScope);
            }
            let member = batch
                .members
                .iter()
                .find(|member| member.id == member_id)
                .ok_or(RegistryError::InvalidParams)?;
            (
                batch.scope.clone(),
                member.run_id.clone(),
                member.attempt_id.clone(),
                member.task_id.clone(),
                member.tab_name.clone(),
            )
        };
        #[cfg(not(test))]
        let _ = &task_id;
        match outcome {
            SpawnOutcome::Started(binding) => {
                validate_text(&binding.pane_id, MAX_ID_BYTES)?;
                validate_text(&binding.pty_instance_id, MAX_ID_BYTES)?;
                if let Some(boot_id) = &binding.boot_id {
                    validate_text(boot_id, MAX_ID_BYTES)?;
                }
                if let Some(provider_session_id) = &binding.provider_session_id {
                    validate_text(provider_session_id, MAX_ID_BYTES)?;
                }
                if self.runs.contains_key(&run_id) {
                    return Err(RegistryError::MemberNotStarting);
                }
                self.ensure_record_capacity(1)?;
                let seq = self.take_seq()?;
                self.runs.insert(
                    run_id.clone(),
                    WorkerRun {
                        #[cfg(test)]
                        task_id,
                        scope,
                        tab_name,
                        #[cfg(test)]
                        attempt_id: attempt_id.clone(),
                        #[cfg(test)]
                        pane_id: binding.pane_id,
                        pty_instance_id: binding.pty_instance_id,
                        worker_revision: 1,
                        control: Control::Agent,
                        process_running: true,
                        slot_held: true,
                        seq,
                    },
                );
                self.set_member_state(batch_id, member_id, MemberStatus::Started);
                Ok(SpawnRecord {
                    batch_id: batch_id.to_owned(),
                    member_id: member_id.to_owned(),
                    attempt_id,
                    run_id: Some(run_id),
                    status: MemberStatus::Started,
                })
            }
            SpawnOutcome::Failed => {
                self.set_member_state(batch_id, member_id, MemberStatus::Failed);
                Ok(SpawnRecord {
                    batch_id: batch_id.to_owned(),
                    member_id: member_id.to_owned(),
                    attempt_id,
                    run_id: None,
                    status: MemberStatus::Failed,
                })
            }
            #[cfg(test)]
            SpawnOutcome::Unknown => {
                self.set_member_state(batch_id, member_id, MemberStatus::Unknown);
                Ok(SpawnRecord {
                    batch_id: batch_id.to_owned(),
                    member_id: member_id.to_owned(),
                    attempt_id,
                    run_id: None,
                    status: MemberStatus::Unknown,
                })
            }
        }
    }
}
