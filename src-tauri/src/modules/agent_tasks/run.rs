use super::*;

impl Registry {
    /// Records PTY exit for a run. The PTY instance id must match the binding
    /// captured at spawn; an exited run keeps its id and revision but frees
    /// its Space slot.
    pub fn record_exit(
        &mut self,
        view: &HostView<'_>,
        run_id: &str,
        pty_instance_id: &str,
    ) -> Result<(), RegistryError> {
        let key = view.scope.key();
        let run = self
            .runs
            .get_mut(run_id)
            .ok_or(RegistryError::WorkerNotFound)?;
        if run.scope != key {
            return Err(RegistryError::CrossScope);
        }
        if run.pty_instance_id.as_str() != pty_instance_id {
            return Err(RegistryError::StaleContext);
        }
        run.process_running = false;
        run.slot_held = false;
        Ok(())
    }

    /// Explicit takeover moves a run to human control, bumps its worker
    /// revision so older control is stale, and cancels pending follow-up
    /// approvals for that run.
    pub fn takeover(
        &mut self,
        view: &HostView<'_>,
        run_id: &str,
        expected_revision: u64,
    ) -> Result<TakeoverResult, RegistryError> {
        let key = self.sync_scope(view)?;
        if !view.permissions.allows(Permission::Takeover) {
            return Err(RegistryError::MissingPermission);
        }
        {
            let run = self.runs.get(run_id).ok_or(RegistryError::WorkerNotFound)?;
            if run.scope != key {
                return Err(RegistryError::CrossScope);
            }
            if run.worker_revision != expected_revision {
                return Err(RegistryError::StaleContext);
            }
        }
        #[cfg(test)]
        {
            let open_approvals: Vec<String> = self
                .approvals
                .iter()
                .filter(|(_, approval)| approval.scope == key)
                .filter(|(_, approval)| {
                    matches!(&approval.target, ApprovalTarget::Run(run) if run == run_id)
                })
                .filter(|(_, approval)| {
                    matches!(
                        approval.state,
                        ApprovalStatus::Pending | ApprovalStatus::Allowed
                    )
                })
                .map(|(id, _)| id.clone())
                .collect();
            for approval_id in open_approvals {
                if let Some(approval) = self.approvals.get_mut(&approval_id) {
                    approval.state = ApprovalStatus::Cancelled;
                }
            }
        }
        let run = self
            .runs
            .get_mut(run_id)
            .ok_or(RegistryError::WorkerNotFound)?;
        run.worker_revision = run
            .worker_revision
            .checked_add(1)
            .ok_or(RegistryError::Capacity)?;
        run.control = Control::Human;
        Ok(TakeoverResult {
            run_id: run_id.to_owned(),
            worker_revision: run.worker_revision,
            control: Control::Human,
        })
    }

    pub fn human_controlled(&self, run_id: &str) -> bool {
        self.runs
            .get(run_id)
            .is_some_and(|run| run.control == Control::Human)
    }

    /// Ends an explicit takeover. The new revision keeps every request made
    /// before or during the takeover stale.
    pub fn give_back(
        &mut self,
        view: &HostView<'_>,
        run_id: &str,
        expected_revision: u64,
    ) -> Result<u64, RegistryError> {
        let key = self.sync_scope(view)?;
        if !view.permissions.allows(Permission::Takeover) {
            return Err(RegistryError::MissingPermission);
        }
        let run = self
            .runs
            .get_mut(run_id)
            .ok_or(RegistryError::WorkerNotFound)?;
        if run.scope != key {
            return Err(RegistryError::CrossScope);
        }
        if run.worker_revision != expected_revision || run.control != Control::Human {
            return Err(RegistryError::StaleContext);
        }
        run.worker_revision = run
            .worker_revision
            .checked_add(1)
            .ok_or(RegistryError::Capacity)?;
        run.control = Control::Agent;
        Ok(run.worker_revision)
    }

    /// Requests a one-time approval for a follow-up assignment to an existing
    /// agent-controlled run. Only host-computed fingerprints and ids are kept.
    #[cfg(test)]
    pub fn request_followup(
        &mut self,
        view: &HostView<'_>,
        run_id: &str,
        expected_revision: u64,
        idempotency_key: &str,
        fingerprint: &str,
        deadline_ms: u64,
    ) -> Result<ApprovalTicket, RegistryError> {
        let key = self.sync_scope(view)?;
        if !view.enabled {
            return Err(RegistryError::OrchestrationOff);
        }
        if !view.permissions.allows(Permission::Assign) {
            return Err(RegistryError::MissingPermission);
        }
        validate_text(idempotency_key, MAX_ID_BYTES)?;
        validate_text(fingerprint, MAX_FINGERPRINT_BYTES)?;
        if deadline_ms <= view.now_ms {
            return Err(RegistryError::InvalidParams);
        }

        let idem_key = (key.clone(), idempotency_key.to_owned());
        let existing = self
            .followup_idempotency
            .get(&idem_key)
            .map(|record| (record.fingerprint.clone(), record.approval_id.clone()));
        if let Some((existing_fingerprint, approval_id)) = existing {
            if existing_fingerprint != fingerprint {
                return Err(RegistryError::IdempotencyConflict);
            }
            match self.approvals.get(&approval_id) {
                Some(approval) => {
                    return Ok(ApprovalTicket {
                        approval_id,
                        deadline_ms: approval.deadline_ms,
                    });
                }
                None => {
                    self.followup_idempotency.remove(&idem_key);
                }
            }
        }

        {
            let run = self.runs.get(run_id).ok_or(RegistryError::WorkerNotFound)?;
            if run.scope != key {
                return Err(RegistryError::CrossScope);
            }
            if run.worker_revision != expected_revision {
                return Err(RegistryError::StaleContext);
            }
            if run.control == Control::Human {
                return Err(RegistryError::HumanControl);
            }
        }
        self.ensure_record_capacity(1)?;
        self.ensure_followup_capacity()?;
        let approval_seq = self.take_seq()?;
        let idem_seq = self.take_seq()?;
        let approval_id = format!("approval-{approval_seq}");
        self.approvals.insert(
            approval_id.clone(),
            Approval {
                scope: key.clone(),
                session_id: view.scope.session_id.clone(),
                deadline_ms,
                activation_epoch: view.activation_epoch,
                fingerprint: fingerprint.to_owned(),
                target: ApprovalTarget::Run(run_id.to_owned()),
                state: ApprovalStatus::Pending,
                seq: approval_seq,
            },
        );
        self.followup_idempotency.insert(
            idem_key,
            FollowupRecord {
                fingerprint: fingerprint.to_owned(),
                approval_id: approval_id.clone(),
                seq: idem_seq,
            },
        );
        Ok(ApprovalTicket {
            approval_id,
            deadline_ms,
        })
    }

    /// Consumes an allowed follow-up approval exactly once after re-checking
    /// the host callback and the current run revision and control state.
    #[cfg(test)]
    pub fn begin_followup(
        &mut self,
        view: &HostView<'_>,
        approval_id: &str,
        expected_revision: u64,
        recheck: impl FnOnce(&ApprovalCheck) -> bool,
    ) -> Result<FollowupDispatch, RegistryError> {
        let key = self.sync_scope(view)?;
        if !view.enabled {
            return Err(RegistryError::OrchestrationOff);
        }
        if !view.permissions.allows(Permission::Assign) {
            return Err(RegistryError::MissingPermission);
        }
        let (scope, target, epoch, state, deadline, fingerprint) =
            match self.approvals.get(approval_id) {
                Some(approval) => (
                    approval.scope.clone(),
                    approval.target.clone(),
                    approval.activation_epoch,
                    approval.state,
                    approval.deadline_ms,
                    approval.fingerprint.clone(),
                ),
                None => return Err(RegistryError::ApprovalNotFound),
            };
        if scope != key {
            return Err(RegistryError::CrossScope);
        }
        let run_id = match target {
            ApprovalTarget::Run(run_id) => run_id,
            ApprovalTarget::Batch(_) => return Err(RegistryError::InvalidParams),
        };
        if epoch != view.activation_epoch {
            return Err(RegistryError::StaleContext);
        }
        match state {
            ApprovalStatus::Allowed => {}
            ApprovalStatus::Pending => return Err(RegistryError::ApprovalRequired),
            ApprovalStatus::Denied => return Err(RegistryError::ApprovalDenied),
            ApprovalStatus::Cancelled | ApprovalStatus::Expired => {
                return Err(RegistryError::ApprovalExpired)
            }
            ApprovalStatus::Consumed => return Err(RegistryError::ApprovalConsumed),
        }
        if view.now_ms > deadline {
            if let Some(approval) = self.approvals.get_mut(approval_id) {
                approval.state = ApprovalStatus::Expired;
            }
            return Err(RegistryError::ApprovalExpired);
        }
        {
            let run = self
                .runs
                .get(&run_id)
                .ok_or(RegistryError::WorkerNotFound)?;
            if run.scope != key {
                return Err(RegistryError::CrossScope);
            }
            if run.worker_revision != expected_revision {
                return Err(RegistryError::StaleContext);
            }
            if run.control == Control::Human {
                return Err(RegistryError::HumanControl);
            }
            if !run.process_running {
                return Err(RegistryError::StaleContext);
            }
        }
        let check = ApprovalCheck {
            approval_id: approval_id.to_owned(),
            target_run_id: Some(run_id.clone()),
            fingerprint,
            activation_epoch: epoch,
        };
        if !recheck(&check) {
            return Err(RegistryError::Cancelled);
        }
        let attempt_seq = self.take_seq()?;
        if let Some(approval) = self.approvals.get_mut(approval_id) {
            approval.state = ApprovalStatus::Consumed;
        }
        let run = self
            .runs
            .get_mut(&run_id)
            .ok_or(RegistryError::WorkerNotFound)?;
        run.worker_revision = run
            .worker_revision
            .checked_add(1)
            .ok_or(RegistryError::Capacity)?;
        Ok(FollowupDispatch {
            approval_id: approval_id.to_owned(),
            run_id,
            attempt_id: format!("attempt-{attempt_seq}"),
            worker_revision: run.worker_revision,
        })
    }
}
