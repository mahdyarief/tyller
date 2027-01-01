use super::*;

const NOW: u64 = 1_000;

fn scope(space: &str, session: &str) -> SpaceScope {
    SpaceScope::new("host-1", space, session).unwrap()
}

fn all_permissions() -> Permissions {
    Permissions::none()
        .allow(Permission::Assign)
        .allow(Permission::Approve)
        .allow(Permission::Takeover)
        .allow(Permission::Stop)
        .allow(Permission::ReportOwn)
}

fn view_with(
    scope: &SpaceScope,
    epoch: u64,
    enabled: bool,
    permissions: Permissions,
    now_ms: u64,
) -> HostView<'_> {
    HostView {
        scope,
        enabled,
        activation_epoch: epoch,
        permissions,
        now_ms,
    }
}

fn make_view(scope: &SpaceScope, epoch: u64, enabled: bool) -> HostView<'_> {
    view_with(scope, epoch, enabled, all_permissions(), NOW)
}

fn request(key: &str, deadline_ms: u64, members: &[(&str, &str)]) -> ReserveRequest {
    ReserveRequest {
        idempotency_key: key.to_owned(),
        fingerprint: format!("batch-{key}"),
        deadline_ms,
        members: members
            .iter()
            .map(|(tab, provider)| MemberSpec {
                tab_name: (*tab).to_owned(),
                provider: (*provider).to_owned(),
                fingerprint: format!("brief-{tab}-{provider}"),
                replaces: None,
            })
            .collect(),
    }
}

fn reserve_approved(
    registry: &mut Registry,
    view: &HostView<'_>,
    request: ReserveRequest,
) -> ReservedBatch {
    let batch = registry.reserve_batch(view, request).unwrap();
    let outcome = registry
        .decide_approval(view, &batch.approval_id, ApprovalDecision::Allow)
        .unwrap();
    assert_eq!(outcome.status, ApprovalStatus::Allowed);
    batch
}

fn start_member(
    registry: &mut Registry,
    view: &HostView<'_>,
    batch: &ReservedBatch,
    index: usize,
) -> MemberStart {
    let member_id = batch.members[index].member_id.clone();
    registry
        .begin_member(view, &batch.batch_id, &member_id, |_| true)
        .unwrap()
}

fn spawn_started(
    registry: &mut Registry,
    view: &HostView<'_>,
    start: &MemberStart,
    pane: &str,
) -> SpawnRecord {
    registry
        .finish_spawn(
            view,
            &start.batch_id,
            &start.member_id,
            SpawnOutcome::Started(SpawnBinding {
                pane_id: pane.to_owned(),
                pty_instance_id: format!("pty-{pane}"),
                pty_generation: 1,
                boot_id: None,
                provider_session_id: Some(format!("provider-{pane}")),
            }),
        )
        .unwrap()
}

#[test]
fn two_spaces_stay_isolated_with_independent_slots() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let scope_b = scope("space-b", "session-b");
    let view_a = make_view(&scope_a, 1, true);
    let view_b = make_view(&scope_b, 1, true);

    let batch_a = reserve_approved(
        &mut registry,
        &view_a,
        request(
            "a-1",
            NOW + 100,
            &[("backend", "claude"), ("frontend", "codex")],
        ),
    );
    let batch_b = reserve_approved(
        &mut registry,
        &view_b,
        request("b-1", NOW + 100, &[("backend", "claude")]),
    );
    assert_ne!(batch_a.batch_id, batch_b.batch_id);

    assert_eq!(
        registry.decide_approval(&view_a, &batch_b.approval_id, ApprovalDecision::Allow),
        Err(RegistryError::CrossScope)
    );

    let start_a = start_member(&mut registry, &view_a, &batch_a, 0);
    let start_b = start_member(&mut registry, &view_b, &batch_b, 0);
    let record_a = spawn_started(&mut registry, &view_a, &start_a, "pane-a");
    let record_b = spawn_started(&mut registry, &view_b, &start_b, "pane-b");
    let run_b = record_b.run_id.expect("run b bound");
    assert!(record_a.run_id.is_some());
    assert_eq!(
        registry.takeover(&view_a, &run_b, 1),
        Err(RegistryError::CrossScope)
    );

    let off_a = view_with(&scope_a, 2, false, all_permissions(), NOW);
    registry.observe_control(&off_a).unwrap();
    let batch_b2 = reserve_approved(
        &mut registry,
        &view_b,
        request(
            "b-2",
            NOW + 100,
            &[("worker-two", "claude"), ("worker-three", "codex")],
        ),
    );
    assert_eq!(batch_b2.members.len(), 2);

    let on_a = make_view(&scope_a, 3, true);
    assert_eq!(
        registry.begin_member(
            &on_a,
            &batch_a.batch_id,
            &batch_a.members[1].member_id,
            |_| true
        ),
        Err(RegistryError::StaleContext)
    );
    let over = request(
        "a-over",
        NOW + 100,
        &[
            ("x1", "claude"),
            ("x2", "claude"),
            ("x3", "claude"),
            ("x4", "claude"),
        ],
    );
    assert_eq!(
        registry.reserve_batch(&on_a, over),
        Err(RegistryError::SlotLimit)
    );
}

#[test]
fn two_workers_bind_attempt_pane_and_pty() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);

    let duplicate = request(
        "dup",
        NOW + 100,
        &[("backend", "claude"), ("backend", "codex")],
    );
    assert_eq!(
        registry.reserve_batch(&view_a, duplicate),
        Err(RegistryError::AmbiguousTab)
    );
    assert_eq!(registry.record_count(), 0);

    let batch = reserve_approved(
        &mut registry,
        &view_a,
        request(
            "batch-1",
            NOW + 100,
            &[("backend", "claude"), ("frontend", "codex")],
        ),
    );
    assert_eq!(batch.members.len(), 2);
    assert_ne!(batch.members[0].attempt_id, batch.members[1].attempt_id);
    assert_eq!(
        registry.decide_approval(&view_a, &batch.approval_id, ApprovalDecision::Deny),
        Err(RegistryError::ApprovalNotPending)
    );

    let first = start_member(&mut registry, &view_a, &batch, 0);
    let first_record = spawn_started(&mut registry, &view_a, &first, "pane-backend");
    let second = start_member(&mut registry, &view_a, &batch, 1);
    let second_record = spawn_started(&mut registry, &view_a, &second, "pane-frontend");
    assert_eq!(first_record.status, MemberStatus::Started);
    assert_eq!(second_record.status, MemberStatus::Started);
    let run_a = first_record.run_id.clone().unwrap();
    let run_b = second_record.run_id.clone().unwrap();
    assert_ne!(run_a, run_b);
    assert_eq!(first.task_id, batch.members[0].task_id);

    let run = registry.runs.get(&run_a).unwrap();
    assert_eq!(run.attempt_id, first.attempt_id);
    assert_eq!(run.pane_id, "pane-backend");
    assert_eq!(run.pty_instance_id, "pty-pane-backend");
    assert_eq!(run.task_id, first.task_id);
    assert_eq!(run.worker_revision, 1);
    assert_eq!(run.control, Control::Agent);
    assert_eq!(registry.active_slots(&scope_a.key()), 2);

    assert_eq!(
        registry.reserve_batch(
            &view_a,
            request("batch-2", NOW + 100, &[("backend", "claude")])
        ),
        Err(RegistryError::AmbiguousTab)
    );
    assert_eq!(
        registry.record_exit(&view_a, &run_a, "pty-other"),
        Err(RegistryError::StaleContext)
    );
    assert_eq!(registry.active_slots(&scope_a.key()), 2);
    registry
        .record_exit(&view_a, &run_a, "pty-pane-backend")
        .unwrap();
    assert_eq!(registry.active_slots(&scope_a.key()), 1);
}

#[test]
fn off_cancels_unstarted_keeps_inflight_and_forces_new_epoch() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_on = make_view(&scope_a, 1, true);
    let batch = reserve_approved(
        &mut registry,
        &view_on,
        request("off-1", NOW + 100, &[("one", "claude"), ("two", "codex")]),
    );
    let start_one = start_member(&mut registry, &view_on, &batch, 0);

    let view_off = view_with(&scope_a, 2, false, all_permissions(), NOW);
    registry.observe_control(&view_off).unwrap();
    let stored = registry.batches.get(&batch.batch_id).unwrap();
    assert_eq!(stored.members[0].state, MemberStatus::Starting);
    assert_eq!(stored.members[1].state, MemberStatus::Cancelled);

    let record = spawn_started(&mut registry, &view_off, &start_one, "pane-one");
    assert_eq!(record.status, MemberStatus::Started);
    assert!(record.run_id.is_some());

    assert_eq!(
        registry.reserve_batch(
            &view_off,
            request("off-2", NOW + 100, &[("three", "claude")])
        ),
        Err(RegistryError::OrchestrationOff)
    );
    let view_on_again = make_view(&scope_a, 3, true);
    assert_eq!(
        registry.begin_member(
            &view_on_again,
            &batch.batch_id,
            &batch.members[1].member_id,
            |_| true
        ),
        Err(RegistryError::StaleContext)
    );
    assert_eq!(
        registry.decide_approval(&view_on_again, &batch.approval_id, ApprovalDecision::Allow),
        Err(RegistryError::StaleContext)
    );
    let fresh = reserve_approved(
        &mut registry,
        &view_on_again,
        request(
            "off-3",
            NOW + 100,
            &[("three", "claude"), ("four", "codex")],
        ),
    );
    assert_eq!(fresh.members.len(), 2);
    assert_eq!(registry.active_slots(&scope_a.key()), 3);
}

#[test]
fn stale_revision_takeover_and_reused_tab_name() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);
    let batch = reserve_approved(
        &mut registry,
        &view_a,
        request("stale-1", NOW + 100, &[("backend", "claude")]),
    );
    let start = start_member(&mut registry, &view_a, &batch, 0);
    let record = spawn_started(&mut registry, &view_a, &start, "pane-1");
    let run_id = record.run_id.clone().unwrap();

    let taken = registry.takeover(&view_a, &run_id, 1).unwrap();
    assert_eq!(taken.control, Control::Human);
    assert_eq!(taken.worker_revision, 2);
    assert_eq!(
        registry.takeover(&view_a, &run_id, 1),
        Err(RegistryError::StaleContext)
    );
    assert_eq!(
        registry.request_followup(&view_a, &run_id, 1, "f-old", "fp-old", NOW + 100),
        Err(RegistryError::StaleContext)
    );
    assert_eq!(
        registry.request_followup(&view_a, &run_id, 2, "f-human", "fp-human", NOW + 100),
        Err(RegistryError::HumanControl)
    );

    let read_only = view_with(
        &scope_a,
        1,
        true,
        Permissions::none().allow(Permission::Assign),
        NOW,
    );
    assert_eq!(
        registry.takeover(&read_only, &run_id, 2),
        Err(RegistryError::MissingPermission)
    );
    assert_eq!(
        registry.give_back(&read_only, &run_id, 2),
        Err(RegistryError::MissingPermission)
    );
    assert_eq!(
        registry.give_back(&view_a, &run_id, 1),
        Err(RegistryError::StaleContext)
    );
    assert_eq!(registry.give_back(&view_a, &run_id, 2), Ok(3));
    assert!(!registry.human_controlled(&run_id));
    // Only a takeover can be given back, and only once.
    assert_eq!(
        registry.give_back(&view_a, &run_id, 3),
        Err(RegistryError::StaleContext)
    );
    assert_eq!(
        registry
            .takeover(&view_a, &run_id, 3)
            .unwrap()
            .worker_revision,
        4
    );

    registry
        .record_exit(&view_a, &run_id, "pty-pane-1")
        .unwrap();
    let batch2 = reserve_approved(
        &mut registry,
        &view_a,
        request("stale-2", NOW + 100, &[("backend", "codex")]),
    );
    assert_ne!(batch2.batch_id, batch.batch_id);
    let start2 = start_member(&mut registry, &view_a, &batch2, 0);
    let record2 = spawn_started(&mut registry, &view_a, &start2, "pane-2");
    assert_ne!(record2.run_id.unwrap(), run_id);

    assert_eq!(
        registry.reconcile_spawn(
            &view_a,
            &batch.batch_id,
            &batch.members[0].member_id,
            SpawnOutcome::Failed
        ),
        Err(RegistryError::MemberNotStarting)
    );
    assert_eq!(
        registry.finish_spawn(
            &view_a,
            &batch.batch_id,
            &batch.members[0].member_id,
            SpawnOutcome::Unknown
        ),
        Err(RegistryError::MemberNotStarting)
    );
    assert_eq!(
        registry.request_followup(&view_a, &run_id, 4, "f-dead", "fp-dead", NOW + 100),
        Err(RegistryError::HumanControl)
    );
}

#[test]
fn takeover_cancels_pending_followup_and_blocks_old_control() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);
    let batch = reserve_approved(
        &mut registry,
        &view_a,
        request("fu-1", NOW + 100, &[("backend", "claude")]),
    );
    let start = start_member(&mut registry, &view_a, &batch, 0);
    let run_id = spawn_started(&mut registry, &view_a, &start, "pane-fu")
        .run_id
        .unwrap();

    let ticket = registry
        .request_followup(&view_a, &run_id, 1, "follow-1", "fp-follow-1", NOW + 100)
        .unwrap();
    let duplicate = registry
        .request_followup(&view_a, &run_id, 1, "follow-1", "fp-follow-1", NOW + 100)
        .unwrap();
    assert_eq!(ticket.approval_id, duplicate.approval_id);
    assert_eq!(
        registry.request_followup(&view_a, &run_id, 1, "follow-1", "fp-other", NOW + 100),
        Err(RegistryError::IdempotencyConflict)
    );

    assert_eq!(
        registry.begin_followup(&view_a, &ticket.approval_id, 1, |_| true),
        Err(RegistryError::ApprovalRequired)
    );
    registry
        .decide_approval(&view_a, &ticket.approval_id, ApprovalDecision::Allow)
        .unwrap();
    assert_eq!(
        registry.begin_followup(&view_a, &ticket.approval_id, 1, |_| false),
        Err(RegistryError::Cancelled)
    );
    let dispatch = registry
        .begin_followup(&view_a, &ticket.approval_id, 1, |check| {
            check.target_run_id.as_deref() == Some(run_id.as_str())
        })
        .unwrap();
    assert_eq!(dispatch.worker_revision, 2);
    assert_eq!(
        registry.begin_followup(&view_a, &ticket.approval_id, 2, |_| true),
        Err(RegistryError::ApprovalConsumed)
    );

    let pending = registry
        .request_followup(&view_a, &run_id, 2, "follow-2", "fp-follow-2", NOW + 100)
        .unwrap();
    let approved = registry
        .request_followup(&view_a, &run_id, 2, "follow-3", "fp-follow-3", NOW + 100)
        .unwrap();
    registry
        .decide_approval(&view_a, &approved.approval_id, ApprovalDecision::Allow)
        .unwrap();
    let taken = registry.takeover(&view_a, &run_id, 2).unwrap();
    assert_eq!(taken.worker_revision, 3);
    assert_eq!(
        registry.decide_approval(&view_a, &pending.approval_id, ApprovalDecision::Allow),
        Err(RegistryError::ApprovalExpired)
    );
    assert_eq!(
        registry.begin_followup(&view_a, &approved.approval_id, 3, |_| true),
        Err(RegistryError::ApprovalExpired)
    );
    assert_eq!(
        registry.begin_followup(&view_a, &pending.approval_id, 3, |_| true),
        Err(RegistryError::ApprovalExpired)
    );
}

#[test]
fn retries_are_idempotent_and_unknown_blocks_respawn() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);
    let req = request(
        "retry-1",
        NOW + 100,
        &[("backend", "claude"), ("frontend", "codex")],
    );
    let first = reserve_approved(&mut registry, &view_a, req.clone());
    let retry = registry.reserve_batch(&view_a, req.clone()).unwrap();
    assert_eq!(retry.batch_id, first.batch_id);
    assert_eq!(retry.approval_id, first.approval_id);
    assert_eq!(retry.members, first.members);
    assert_eq!(registry.active_slots(&scope_a.key()), 2);
    let mut changed = req.clone();
    changed.fingerprint = "batch-retry-1-changed".to_owned();
    assert_eq!(
        registry.reserve_batch(&view_a, changed),
        Err(RegistryError::IdempotencyConflict)
    );

    let start = start_member(&mut registry, &view_a, &first, 0);
    let unknown = registry
        .finish_spawn(
            &view_a,
            &start.batch_id,
            &start.member_id,
            SpawnOutcome::Unknown,
        )
        .unwrap();
    assert_eq!(unknown.status, MemberStatus::Unknown);
    assert!(unknown.run_id.is_none());
    assert_eq!(registry.active_slots(&scope_a.key()), 2);
    assert_eq!(
        registry.reserve_batch(&view_a, req.clone()),
        Err(RegistryError::IdempotencyUnknown)
    );
    let extra = request(
        "retry-extra",
        NOW + 100,
        &[("one", "claude"), ("two", "claude"), ("three", "claude")],
    );
    assert_eq!(
        registry.reserve_batch(&view_a, extra),
        Err(RegistryError::SlotLimit)
    );

    let resolved = registry
        .reconcile_spawn(
            &view_a,
            &start.batch_id,
            &start.member_id,
            SpawnOutcome::Started(SpawnBinding {
                pane_id: "pane-reconciled".to_owned(),
                pty_instance_id: "pty-reconciled".to_owned(),
                pty_generation: 2,
                boot_id: None,
                provider_session_id: None,
            }),
        )
        .unwrap();
    assert_eq!(resolved.status, MemberStatus::Started);
    assert_eq!(resolved.run_id, Some(start.run_id.clone()));
    let bound = registry.runs.get(&start.run_id).unwrap();
    assert_eq!(bound.attempt_id, start.attempt_id);
    assert_eq!(bound.pane_id, "pane-reconciled");
    let replay = registry.reserve_batch(&view_a, req).unwrap();
    assert_eq!(replay.batch_id, first.batch_id);

    let second = start_member(&mut registry, &view_a, &first, 1);
    registry
        .finish_spawn(
            &view_a,
            &second.batch_id,
            &second.member_id,
            SpawnOutcome::Unknown,
        )
        .unwrap();
    assert_eq!(registry.active_slots(&scope_a.key()), 2);
    let still_unknown = registry
        .reconcile_spawn(
            &view_a,
            &second.batch_id,
            &second.member_id,
            SpawnOutcome::Unknown,
        )
        .unwrap();
    assert_eq!(still_unknown.status, MemberStatus::Unknown);
    assert_eq!(registry.active_slots(&scope_a.key()), 2);
    let failed = registry
        .reconcile_spawn(
            &view_a,
            &second.batch_id,
            &second.member_id,
            SpawnOutcome::Failed,
        )
        .unwrap();
    assert_eq!(failed.status, MemberStatus::Failed);
    assert_eq!(registry.active_slots(&scope_a.key()), 1);
    assert_eq!(
        registry.reconcile_spawn(
            &view_a,
            &second.batch_id,
            &second.member_id,
            SpawnOutcome::Failed
        ),
        Err(RegistryError::MemberNotStarting)
    );
    let fresh = reserve_approved(
        &mut registry,
        &view_a,
        request(
            "retry-fresh",
            NOW + 100,
            &[("one", "claude"), ("two", "claude")],
        ),
    );
    assert_eq!(fresh.members.len(), 2);
}

#[test]
fn approval_expiry_session_binding_and_denial() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let other_session = scope("space-a", "session-other");
    let view_a = make_view(&scope_a, 1, true);

    let pending_batch = registry
        .reserve_batch(
            &view_a,
            request("exp-1", NOW + 50, &[("backend", "claude")]),
        )
        .unwrap();
    assert_eq!(
        registry.begin_member(
            &view_a,
            &pending_batch.batch_id,
            &pending_batch.members[0].member_id,
            |_| true
        ),
        Err(RegistryError::ApprovalRequired)
    );

    let view_other = make_view(&other_session, 1, true);
    assert_eq!(
        registry.decide_approval(
            &view_other,
            &pending_batch.approval_id,
            ApprovalDecision::Allow
        ),
        Err(RegistryError::SessionMismatch)
    );
    let no_approve = view_with(
        &scope_a,
        1,
        true,
        Permissions::none().allow(Permission::Assign),
        NOW,
    );
    assert_eq!(
        registry.decide_approval(
            &no_approve,
            &pending_batch.approval_id,
            ApprovalDecision::Allow
        ),
        Err(RegistryError::MissingPermission)
    );

    let late = view_with(&scope_a, 1, true, all_permissions(), NOW + 101);
    assert_eq!(
        registry.decide_approval(&late, &pending_batch.approval_id, ApprovalDecision::Allow),
        Err(RegistryError::ApprovalExpired)
    );

    let commit_batch = reserve_approved(
        &mut registry,
        &view_a,
        request("exp-commit", NOW + 50, &[("one", "claude")]),
    );
    assert_eq!(
        registry.begin_member(
            &late,
            &commit_batch.batch_id,
            &commit_batch.members[0].member_id,
            |_| true
        ),
        Err(RegistryError::ApprovalExpired)
    );

    let denied_batch = registry
        .reserve_batch(&view_a, request("deny-1", NOW + 100, &[("two", "codex")]))
        .unwrap();
    let denied = registry
        .decide_approval(&view_a, &denied_batch.approval_id, ApprovalDecision::Deny)
        .unwrap();
    assert_eq!(denied.status, ApprovalStatus::Denied);
    assert_eq!(
        registry.decide_approval(&view_a, &denied_batch.approval_id, ApprovalDecision::Allow),
        Err(RegistryError::ApprovalNotPending)
    );
    assert_eq!(
        registry.begin_member(
            &view_a,
            &denied_batch.batch_id,
            &denied_batch.members[0].member_id,
            |_| true
        ),
        Err(RegistryError::ApprovalDenied)
    );
}

#[test]
fn reserve_retry_after_deadline_expires_without_holding_slot() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);
    let req = request("dl-1", NOW + 100, &[("backend", "claude")]);
    let first = registry.reserve_batch(&view_a, req.clone()).unwrap();
    assert_eq!(registry.active_slots(&scope_a.key()), 1);

    let late = view_with(&scope_a, 1, true, all_permissions(), NOW + 101);
    assert_eq!(
        registry.reserve_batch(&late, req.clone()),
        Err(RegistryError::InvalidParams)
    );
    assert_eq!(registry.active_slots(&scope_a.key()), 0);
    assert_eq!(registry.runs.len(), 0);

    let mut fresh_deadline = req.clone();
    fresh_deadline.deadline_ms = NOW + 500;
    assert_eq!(
        registry.reserve_batch(&late, fresh_deadline),
        Err(RegistryError::ApprovalExpired)
    );
    assert_eq!(registry.active_slots(&scope_a.key()), 0);

    assert_eq!(
        registry.decide_approval(&late, &first.approval_id, ApprovalDecision::Allow),
        Err(RegistryError::ApprovalExpired)
    );
    assert_eq!(
        registry.begin_member(&late, &first.batch_id, &first.members[0].member_id, |_| {
            true
        }),
        Err(RegistryError::ApprovalExpired)
    );
    let reuse = reserve_approved(
        &mut registry,
        &late,
        request("dl-2", NOW + 200, &[("backend", "claude")]),
    );
    assert_ne!(reuse.batch_id, first.batch_id);
    assert_eq!(reuse.members.len(), 1);
    assert_eq!(registry.active_slots(&scope_a.key()), 1);
}

#[test]
fn consumed_partial_batch_expires_reserved_members_on_deadline() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);
    let batch = reserve_approved(
        &mut registry,
        &view_a,
        request(
            "partial-1",
            NOW + 100,
            &[("one", "claude"), ("two", "codex")],
        ),
    );
    let start_one = start_member(&mut registry, &view_a, &batch, 0);
    spawn_started(&mut registry, &view_a, &start_one, "pane-one");
    assert_eq!(registry.active_slots(&scope_a.key()), 2);

    let late = view_with(&scope_a, 1, true, all_permissions(), NOW + 101);
    registry.observe_control(&late).unwrap();
    let stored = registry.batches.get(&batch.batch_id).unwrap();
    assert_eq!(stored.members[0].state, MemberStatus::Started);
    assert_eq!(stored.members[1].state, MemberStatus::Cancelled);
    assert_eq!(
        registry.approvals.get(&batch.approval_id).unwrap().state,
        ApprovalStatus::Expired
    );
    assert_eq!(registry.active_slots(&scope_a.key()), 1);
    assert_eq!(
        registry.begin_member(&late, &batch.batch_id, &batch.members[1].member_id, |_| {
            true
        }),
        Err(RegistryError::ApprovalExpired)
    );

    let abandon = reserve_approved(
        &mut registry,
        &late,
        request("partial-2", NOW + 200, &[("three", "claude")]),
    );
    registry.abandon_batch(&abandon.batch_id);
    assert_eq!(
        registry.batches.get(&abandon.batch_id).unwrap().members[0].state,
        MemberStatus::Cancelled
    );
    assert_eq!(
        registry.begin_member(
            &late,
            &abandon.batch_id,
            &abandon.members[0].member_id,
            |_| true
        ),
        Err(RegistryError::Cancelled)
    );

    // Refused after it was begun, before it got a terminal.
    let request = |key| request(key, NOW + 200, &[("four", "claude")]);
    let refused = reserve_approved(&mut registry, &late, request("partial-3"));
    start_member(&mut registry, &late, &refused, 0);
    assert_eq!(
        registry.reserve_batch(&late, request("partial-4")),
        Err(RegistryError::AmbiguousTab)
    );
    registry.abandon_batch(&refused.batch_id);
    assert_eq!(registry.active_slots(&scope_a.key()), 1);
    assert!(registry.reserve_batch(&late, request("partial-4")).is_ok());
    // A worker that runs keeps its name.
    registry.abandon_batch(&batch.batch_id);
    assert!(registry.tab_name_in_use(&scope_a.key(), "one", None));
}

#[test]
fn failed_second_member_after_first_spawn_frees_only_second_tab() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);
    let batch = reserve_approved(
        &mut registry,
        &view_a,
        request(
            "partial-1",
            NOW + 100,
            &[("backend", "claude"), ("frontend", "codex")],
        ),
    );
    let first_start = start_member(&mut registry, &view_a, &batch, 0);
    let first_record = spawn_started(&mut registry, &view_a, &first_start, "pane-backend");
    assert_eq!(first_record.status, MemberStatus::Started);
    let run_id = first_record.run_id.clone().unwrap();

    let second_start = start_member(&mut registry, &view_a, &batch, 1);
    let second_record = registry
        .finish_spawn(
            &view_a,
            &second_start.batch_id,
            &second_start.member_id,
            SpawnOutcome::Failed,
        )
        .unwrap();
    assert_eq!(second_record.status, MemberStatus::Failed);
    assert!(second_record.run_id.is_none());
    assert_eq!(registry.active_slots(&scope_a.key()), 1);
    assert_eq!(registry.runs.len(), 1);
    assert_eq!(registry.runs.get(&run_id).unwrap().tab_name, "backend");
    assert_eq!(
        registry.begin_member(
            &view_a,
            &batch.batch_id,
            &batch.members[1].member_id,
            |_| true
        ),
        Err(RegistryError::MemberNotReserved)
    );
    assert_eq!(
        registry.finish_spawn(
            &view_a,
            &batch.batch_id,
            &batch.members[1].member_id,
            SpawnOutcome::Failed
        ),
        Err(RegistryError::MemberNotStarting)
    );
    assert_eq!(
        registry.decide_approval(&view_a, &batch.approval_id, ApprovalDecision::Allow),
        Err(RegistryError::ApprovalNotPending)
    );

    assert_eq!(
        registry.reserve_batch(
            &view_a,
            request("partial-2", NOW + 100, &[("backend", "claude")])
        ),
        Err(RegistryError::AmbiguousTab)
    );
    let reuse = reserve_approved(
        &mut registry,
        &view_a,
        request("partial-3", NOW + 100, &[("frontend", "claude")]),
    );
    assert_eq!(reuse.members.len(), 1);
    assert_eq!(registry.active_slots(&scope_a.key()), 2);
}

#[test]
fn retry_never_duplicates_spawn_attempts_or_runs() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);
    let req = request(
        "dup-spawn-1",
        NOW + 100,
        &[("backend", "claude"), ("frontend", "codex")],
    );
    let batch = reserve_approved(&mut registry, &view_a, req.clone());

    let start = start_member(&mut registry, &view_a, &batch, 0);
    assert_eq!(
        registry.begin_member(
            &view_a,
            &batch.batch_id,
            &batch.members[0].member_id,
            |_| true
        ),
        Err(RegistryError::MemberNotReserved)
    );
    let record = spawn_started(&mut registry, &view_a, &start, "pane-backend");
    let run_id = record.run_id.clone().unwrap();
    assert_eq!(
        registry.begin_member(
            &view_a,
            &batch.batch_id,
            &batch.members[0].member_id,
            |_| true
        ),
        Err(RegistryError::MemberNotReserved)
    );
    assert_eq!(
        registry.finish_spawn(
            &view_a,
            &start.batch_id,
            &start.member_id,
            SpawnOutcome::Unknown
        ),
        Err(RegistryError::MemberNotStarting)
    );
    assert_eq!(registry.runs.len(), 1);

    let retry = registry.reserve_batch(&view_a, req.clone()).unwrap();
    assert_eq!(retry.batch_id, batch.batch_id);
    assert_eq!(retry.members[0].attempt_id, start.attempt_id);
    assert_eq!(retry.members[0].run_id, run_id);
    assert_eq!(retry.members[0].status, MemberStatus::Started);
    assert_eq!(registry.runs.len(), 1);
    assert_eq!(registry.active_slots(&scope_a.key()), 2);

    assert_eq!(
        registry.reserve_batch(
            &view_a,
            request("dup-spawn-2", NOW + 100, &[("backend", "claude")])
        ),
        Err(RegistryError::AmbiguousTab)
    );

    let second = start_member(&mut registry, &view_a, &batch, 1);
    registry
        .finish_spawn(
            &view_a,
            &second.batch_id,
            &second.member_id,
            SpawnOutcome::Failed,
        )
        .unwrap();
    let replay = registry.reserve_batch(&view_a, req).unwrap();
    assert_eq!(replay.batch_id, batch.batch_id);
    assert_eq!(replay.members[1].attempt_id, second.attempt_id);
    assert_eq!(replay.members[1].status, MemberStatus::Failed);
    assert_eq!(
        registry.finish_spawn(
            &view_a,
            &second.batch_id,
            &second.member_id,
            SpawnOutcome::Failed
        ),
        Err(RegistryError::MemberNotStarting)
    );
    assert_eq!(registry.runs.len(), 1);
    assert_eq!(registry.active_slots(&scope_a.key()), 1);
}

#[test]
fn registry_state_stays_bounded() {
    let mut registry = Registry::new();
    let scope_a = scope("space-a", "session-a");
    let view_a = make_view(&scope_a, 1, true);
    for index in 0..140u64 {
        let key = format!("loop-{index}");
        let batch = reserve_approved(
            &mut registry,
            &view_a,
            request(&key, NOW + 100, &[("worker", "claude")]),
        );
        let start = start_member(&mut registry, &view_a, &batch, 0);
        let record = registry
            .finish_spawn(
                &view_a,
                &start.batch_id,
                &start.member_id,
                SpawnOutcome::Failed,
            )
            .unwrap();
        assert_eq!(record.status, MemberStatus::Failed);
    }
    assert!(registry.record_count() <= MAX_RECORDS);
    assert!(registry.idempotency.len() <= MAX_IDEMPOTENCY_RECORDS);
    assert!(registry.followup_idempotency.len() <= MAX_IDEMPOTENCY_RECORDS);
    assert_eq!(registry.active_slots(&scope_a.key()), 0);
    let final_batch = reserve_approved(
        &mut registry,
        &view_a,
        request("final", NOW + 100, &[("worker", "claude")]),
    );
    assert_eq!(final_batch.members.len(), 1);
}

#[test]
fn lost_connection_retries_keep_one_run_and_refuse_another_session() {
    let mut registry = Registry::new();
    let owner = scope("space-a", "session-a");
    let intruder = scope("space-a", "session-b");
    let view = make_view(&owner, 1, true);
    let other = make_view(&intruder, 1, true);
    let req = request("lost-1", NOW + 100, &[("backend", "claude")]);
    let refused = |registry: &mut Registry, approval_id: &str| {
        assert_eq!(
            registry.reserve_batch(&other, req.clone()),
            Err(RegistryError::SessionMismatch)
        );
        assert_eq!(
            registry.decide_approval(&other, approval_id, ApprovalDecision::Allow),
            Err(RegistryError::SessionMismatch)
        );
    };

    // The response to the approval is lost: the decision is already recorded.
    let batch = reserve_approved(&mut registry, &view, req.clone());
    refused(&mut registry, &batch.approval_id);
    assert_eq!(registry.reserve_batch(&view, req.clone()).unwrap(), batch);
    assert_eq!(
        registry.decide_approval(&view, &batch.approval_id, ApprovalDecision::Allow),
        Err(RegistryError::ApprovalNotPending)
    );

    // The connection drops while the process is starting.
    let start = start_member(&mut registry, &view, &batch, 0);
    refused(&mut registry, &batch.approval_id);
    let retry = registry.reserve_batch(&view, req.clone()).unwrap();
    assert_eq!(retry.members[0].status, MemberStatus::Starting);
    assert_eq!(retry.members[0].run_id, start.run_id);
    assert_eq!(
        registry.begin_member(&view, &batch.batch_id, &start.member_id, |_| true),
        Err(RegistryError::MemberNotReserved)
    );
    let run_id = spawn_started(&mut registry, &view, &start, "pane-a")
        .run_id
        .unwrap();
    assert_eq!(run_id, start.run_id);

    // The worker is running when the client returns, even past the deadline.
    refused(&mut registry, &batch.approval_id);
    let retry = registry.reserve_batch(&view, req.clone()).unwrap();
    assert_eq!(retry.members[0].status, MemberStatus::Started);
    assert_eq!(retry.members[0].run_id, run_id);
    let late = view_with(&owner, 1, true, all_permissions(), NOW + 101);
    let mut late_req = req.clone();
    late_req.deadline_ms = NOW + 200;
    assert_eq!(
        registry.reserve_batch(&late, late_req),
        Err(RegistryError::ApprovalExpired)
    );
    assert_eq!(registry.runs.len(), 1);
    assert_eq!(registry.active_slots(&owner.key()), 1);
    let run = registry.runs.get(&run_id).unwrap();
    assert_eq!(run.task_id, batch.members[0].task_id);
    assert_eq!(run.control, Control::Agent);
}

#[test]
fn a_next_task_takes_the_slot_and_name_of_the_run_it_replaces() {
    let scope = SpaceScope::new("boot", "space", "session").unwrap();
    let view = make_view(&scope, 1, true);
    let mut registry = Registry::default();
    let first = [
        ("a", "codex"),
        ("b", "codex"),
        ("c", "codex"),
        ("d", "codex"),
    ];
    let batch = reserve_approved(&mut registry, &view, request("one", NOW + 1_000, &first));
    let mut runs = Vec::new();
    for (n, member) in batch.members.iter().enumerate() {
        registry
            .begin_member(&view, &batch.batch_id, &member.member_id, |_| true)
            .unwrap();
        let bound = SpawnOutcome::Started(SpawnBinding {
            pane_id: n.to_string(),
            pty_instance_id: n.to_string(),
            pty_generation: 1,
            boot_id: None,
            provider_session_id: None,
        });
        let made = registry
            .finish_spawn(&view, &batch.batch_id, &member.member_id, bound)
            .unwrap();
        runs.push(made.run_id.unwrap());
    }
    let next = |key: &str, name: &str, replaces: Option<&str>| {
        let mut request = request(key, NOW + 1_000, &[(name, "codex")]);
        request.members[0].replaces = replaces.map(str::to_owned);
        request
    };
    let full = Err(RegistryError::SlotLimit);
    assert_eq!(registry.reserve_batch(&view, next("new", "e", None)), full);
    assert_eq!(
        registry.reserve_batch(&view, next("gone", "e", Some("run-0"))),
        full
    );
    let other = registry.reserve_batch(&view, next("other", "b", Some(&runs[0])));
    assert_eq!(other, Err(RegistryError::AmbiguousTab));
    registry
        .reserve_batch(&view, next("same", "a", Some(&runs[0])))
        .unwrap();
    // The same run cannot make room twice.
    assert_eq!(
        registry.reserve_batch(&view, next("again", "e", Some(&runs[0]))),
        full
    );
}
