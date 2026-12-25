//! Stage 0P pure task registry for host-owned multi-agent orchestration.
//!
//! No I/O, no clock, no persistence and no new dependencies. The host owns one
//! `Registry` behind its single lock and passes a trusted [`HostView`] on every
//! call: host/space/session identity, orchestration `enabled`,
//! `activation_epoch`, caller permissions and the current time. Preference
//! storage stays in the host. This module keeps only bounded workflow
//! bookkeeping. Briefs, transcripts and tokens are never stored; only
//! host-computed fingerprints and host-assigned identities are kept.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

pub(crate) mod mailbox;

pub const MAX_ACTIVE_WORKERS_PER_SPACE: usize = 4;
pub const MAX_BATCH_MEMBERS: usize = MAX_ACTIVE_WORKERS_PER_SPACE;
pub const MAX_SPACES: usize = 8;
pub const MAX_RECORDS: usize = 128;
const MAX_IDEMPOTENCY_RECORDS: usize = 128;
const MAX_ID_BYTES: usize = 128;
pub const MAX_TAB_NAME_BYTES: usize = 64;
const MAX_PROVIDER_BYTES: usize = 64;
const MAX_FINGERPRINT_BYTES: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Assign,
    Approve,
    Takeover,
    Stop,
    #[cfg(test)]
    ReportOwn,
}

impl Permission {
    const fn bit(self) -> u8 {
        match self {
            Self::Assign => 1,
            Self::Approve => 2,
            Self::Takeover => 4,
            Self::Stop => 8,
            #[cfg(test)]
            Self::ReportOwn => 16,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Permissions(u8);

impl Permissions {
    pub const fn none() -> Self {
        Self(0)
    }

    pub const fn allow(self, permission: Permission) -> Self {
        Self(self.0 | permission.bit())
    }

    pub const fn allows(self, permission: Permission) -> bool {
        self.0 & permission.bit() != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct SpaceScope {
    pub host_id: String,
    pub space_id: String,
    pub session_id: String,
}

impl SpaceScope {
    pub fn new(host_id: &str, space_id: &str, session_id: &str) -> Result<Self, RegistryError> {
        Ok(Self {
            host_id: validate_text(host_id, MAX_ID_BYTES)?.to_owned(),
            space_id: validate_text(space_id, MAX_ID_BYTES)?.to_owned(),
            session_id: validate_text(session_id, MAX_ID_BYTES)?.to_owned(),
        })
    }

    fn key(&self) -> ScopeKey {
        ScopeKey {
            host_id: self.host_id.clone(),
            space_id: self.space_id.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HostView<'a> {
    /// Trusted host-derived identity; never read from an untrusted payload.
    pub scope: &'a SpaceScope,
    /// Orchestration preference supplied by the host on every action.
    pub enabled: bool,
    /// Activation epoch supplied by the host; increments on every ON/OFF.
    pub activation_epoch: u64,
    /// Permissions verified by the host for this caller and action.
    pub permissions: Permissions,
    /// Host clock in milliseconds, used only for approval deadlines.
    pub now_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegistryError {
    OrchestrationOff,
    MissingPermission,
    SessionMismatch,
    CrossScope,
    #[cfg(test)]
    HumanControl,
    ApprovalRequired,
    ApprovalDenied,
    ApprovalExpired,
    ApprovalNotFound,
    ApprovalNotPending,
    #[cfg(test)]
    ApprovalConsumed,
    BatchNotFound,
    WorkerNotFound,
    AmbiguousTab,
    IdempotencyConflict,
    IdempotencyUnknown,
    SlotLimit,
    MemberNotStarting,
    MemberNotReserved,
    StaleContext,
    Cancelled,
    Capacity,
    InvalidParams,
}

impl RegistryError {
    pub const fn code(self) -> &'static str {
        match self {
            Self::OrchestrationOff
            | Self::MissingPermission
            | Self::SessionMismatch
            | Self::CrossScope
            | Self::ApprovalRequired => "forbidden",
            #[cfg(test)]
            Self::HumanControl => "forbidden",
            Self::ApprovalDenied => "approval_denied",
            Self::ApprovalExpired => "approval_expired",
            Self::ApprovalNotFound | Self::BatchNotFound | Self::WorkerNotFound => "not_found",
            Self::ApprovalNotPending
            | Self::AmbiguousTab
            | Self::IdempotencyConflict
            | Self::MemberNotStarting
            | Self::MemberNotReserved
            | Self::Capacity => "conflict",
            Self::SlotLimit => "limit_reached",
            #[cfg(test)]
            Self::ApprovalConsumed => "conflict",
            Self::IdempotencyUnknown => "timeout",
            Self::StaleContext => "stale_context",
            Self::Cancelled => "cancelled",
            Self::InvalidParams => "invalid_params",
        }
    }
}

impl RegistryError {
    pub const fn detail(self) -> &'static str {
        match self {
            Self::OrchestrationOff => "orchestration_off",
            Self::MissingPermission => "missing_permission",
            Self::SessionMismatch => "session_mismatch",
            Self::CrossScope => "cross_scope",
            #[cfg(test)]
            Self::HumanControl => "human_control",
            Self::ApprovalRequired => "approval_required",
            Self::ApprovalDenied => "denied",
            Self::ApprovalExpired => "expired",
            Self::ApprovalNotFound => "approval_not_found",
            Self::ApprovalNotPending => "approval_resolved",
            #[cfg(test)]
            Self::ApprovalConsumed => "approval_consumed",
            Self::BatchNotFound => "batch_not_found",
            Self::WorkerNotFound => "worker_not_found",
            Self::AmbiguousTab => "ambiguous_tab",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::IdempotencyUnknown => "result_unknown",
            Self::SlotLimit => "slot_limit",
            Self::MemberNotStarting => "member_state",
            Self::MemberNotReserved => "member_state",
            Self::StaleContext => "stale",
            Self::Cancelled => "cancelled",
            Self::Capacity => "capacity",
            Self::InvalidParams => "invalid_params",
        }
    }
}

impl fmt::Display for RegistryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code(), self.detail())
    }
}

impl std::error::Error for RegistryError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemberStatus {
    Reserved,
    Starting,
    Started,
    Failed,
    Unknown,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    Agent,
    Human,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalDecision {
    Allow,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalStatus {
    Pending,
    Allowed,
    Denied,
    Consumed,
    Cancelled,
    Expired,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberSpec {
    pub tab_name: String,
    pub provider: String,
    /// Host-computed fingerprint of the brief; the brief itself is never stored.
    pub fingerprint: String,
    /// The run whose slot and name this member takes over.
    pub replaces: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReserveRequest {
    pub idempotency_key: String,
    /// Host-computed fingerprint of the whole batch request.
    pub fingerprint: String,
    pub deadline_ms: u64,
    pub members: Vec<MemberSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservedBatch {
    pub batch_id: String,
    pub approval_id: String,
    pub members: Vec<ReservedMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReservedMember {
    pub member_id: String,
    pub tab_name: String,
    pub provider: String,
    pub fingerprint: String,
    pub task_id: String,
    pub attempt_id: String,
    pub run_id: String,
    pub status: MemberStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnBinding {
    pub pane_id: String,
    pub pty_instance_id: String,
    pub pty_generation: u64,
    pub boot_id: Option<String>,
    pub provider_session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnOutcome {
    Started(SpawnBinding),
    Failed,
    #[cfg(test)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberStart {
    pub batch_id: String,
    pub member_id: String,
    pub tab_name: String,
    pub provider: String,
    pub task_id: String,
    pub attempt_id: String,
    pub run_id: String,
    pub activation_epoch: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnRecord {
    pub batch_id: String,
    pub member_id: String,
    pub attempt_id: String,
    pub run_id: Option<String>,
    pub status: MemberStatus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalOutcome {
    pub approval_id: String,
    pub status: ApprovalStatus,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalTicket {
    pub approval_id: String,
    pub deadline_ms: u64,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalCheck {
    pub approval_id: String,
    pub target_run_id: Option<String>,
    pub fingerprint: String,
    pub activation_epoch: u64,
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FollowupDispatch {
    pub approval_id: String,
    pub run_id: String,
    pub attempt_id: String,
    pub worker_revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TakeoverResult {
    pub run_id: String,
    pub worker_revision: u64,
    pub control: Control,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ScopeKey {
    host_id: String,
    space_id: String,
}

#[derive(Debug, Clone)]
struct Member {
    id: String,
    tab_name: String,
    provider: String,
    fingerprint: String,
    task_id: String,
    attempt_id: String,
    run_id: String,
    state: MemberStatus,
}

impl Member {
    fn snapshot(&self) -> ReservedMember {
        ReservedMember {
            member_id: self.id.clone(),
            tab_name: self.tab_name.clone(),
            provider: self.provider.clone(),
            fingerprint: self.fingerprint.clone(),
            task_id: self.task_id.clone(),
            attempt_id: self.attempt_id.clone(),
            run_id: self.run_id.clone(),
            status: self.state,
        }
    }
}

#[derive(Debug, Clone)]
struct Batch {
    id: String,
    scope: ScopeKey,
    approval_id: String,
    activation_epoch: u64,
    members: Vec<Member>,
    seq: u64,
}

impl Batch {
    fn reserved_snapshot(&self) -> ReservedBatch {
        ReservedBatch {
            batch_id: self.id.clone(),
            approval_id: self.approval_id.clone(),
            members: self.members.iter().map(Member::snapshot).collect(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ApprovalTarget {
    Batch(String),
    #[cfg(test)]
    Run(String),
}

#[derive(Debug, Clone)]
struct Approval {
    scope: ScopeKey,
    session_id: String,
    deadline_ms: u64,
    activation_epoch: u64,
    #[cfg(test)]
    fingerprint: String,
    target: ApprovalTarget,
    state: ApprovalStatus,
    #[cfg(test)]
    seq: u64,
}

#[derive(Debug, Clone)]
struct WorkerRun {
    #[cfg(test)]
    task_id: String,
    scope: ScopeKey,
    tab_name: String,
    #[cfg(test)]
    attempt_id: String,
    #[cfg(test)]
    pane_id: String,
    pty_instance_id: String,
    worker_revision: u64,
    control: Control,
    process_running: bool,
    slot_held: bool,
    seq: u64,
}

#[derive(Debug, Clone)]
struct IdempotencyRecord {
    fingerprint: String,
    batch_id: String,
}

#[cfg(test)]
#[derive(Debug, Clone)]
struct FollowupRecord {
    fingerprint: String,
    approval_id: String,
    seq: u64,
}

#[derive(Debug, Default)]
pub struct Registry {
    spaces: BTreeMap<ScopeKey, ()>,
    batches: BTreeMap<String, Batch>,
    approvals: BTreeMap<String, Approval>,
    runs: BTreeMap<String, WorkerRun>,
    idempotency: BTreeMap<(ScopeKey, String), IdempotencyRecord>,
    #[cfg(test)]
    followup_idempotency: BTreeMap<(ScopeKey, String), FollowupRecord>,
    next_seq: u64,
}

fn validate_text(value: &str, max: usize) -> Result<&str, RegistryError> {
    if value.is_empty()
        || value.trim() != value
        || value.len() > max
        || value
            .bytes()
            .any(|byte| byte == 0 || byte.is_ascii_control())
    {
        Err(RegistryError::InvalidParams)
    } else {
        Ok(value)
    }
}

fn validate_request(request: &ReserveRequest, now_ms: u64) -> Result<(), RegistryError> {
    validate_text(&request.idempotency_key, MAX_ID_BYTES)?;
    validate_text(&request.fingerprint, MAX_FINGERPRINT_BYTES)?;
    if request.deadline_ms <= now_ms {
        return Err(RegistryError::InvalidParams);
    }
    if request.members.is_empty() || request.members.len() > MAX_BATCH_MEMBERS {
        return Err(RegistryError::InvalidParams);
    }
    for (index, member) in request.members.iter().enumerate() {
        validate_text(&member.tab_name, MAX_TAB_NAME_BYTES)?;
        validate_text(&member.provider, MAX_PROVIDER_BYTES)?;
        validate_text(&member.fingerprint, MAX_FINGERPRINT_BYTES)?;
        for previous in &request.members[..index] {
            if previous.tab_name == member.tab_name {
                return Err(RegistryError::AmbiguousTab);
            }
        }
    }
    Ok(())
}

fn consider_prune(best: &mut Option<(u64, PruneKind)>, candidate: (u64, PruneKind)) {
    let replace = match best {
        None => true,
        Some((seq, _)) => candidate.0 < *seq,
    };
    if replace {
        *best = Some(candidate);
    }
}

enum PruneKind {
    Run(String),
    Batch(String),
    #[cfg(test)]
    RunApproval(String),
}

impl Registry {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    fn take_seq(&mut self) -> Result<u64, RegistryError> {
        let next = self
            .next_seq
            .checked_add(1)
            .ok_or(RegistryError::Capacity)?;
        self.next_seq = next;
        Ok(next)
    }

    fn record_count(&self) -> usize {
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

    fn sync_scope(&mut self, view: &HostView<'_>) -> Result<ScopeKey, RegistryError> {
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

    pub fn abandon_batch(&mut self, batch_id: &str) {
        self.cancel_reserved_members(batch_id);
    }

    fn cancel_reserved_members(&mut self, batch_id: &str) {
        if let Some(batch) = self.batches.get_mut(batch_id) {
            for member in &mut batch.members {
                if member.state == MemberStatus::Reserved {
                    member.state = MemberStatus::Cancelled;
                }
            }
        }
    }

    fn set_member_state(&mut self, batch_id: &str, member_id: &str, state: MemberStatus) {
        if let Some(batch) = self.batches.get_mut(batch_id) {
            if let Some(member) = batch.members.iter_mut().find(|m| m.id == member_id) {
                member.state = state;
            }
        }
    }

    fn active_slots(&self, scope: &ScopeKey) -> usize {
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

    fn holds_slot(&self, scope: &ScopeKey, run_id: &str) -> bool {
        self.runs.get(run_id).is_some_and(|run| &run.scope == scope && run.slot_held)
    }

    fn tab_name_in_use(&self, scope: &ScopeKey, tab_name: &str, except: Option<&str>) -> bool {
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

    fn ensure_record_capacity(&mut self, extra: usize) -> Result<(), RegistryError> {
        while self.record_count() + extra > MAX_RECORDS {
            if !self.prune_one_terminal() {
                return Err(RegistryError::Capacity);
            }
        }
        Ok(())
    }

    fn ensure_idempotency_capacity(&mut self) -> Result<(), RegistryError> {
        while self.idempotency.len() >= MAX_IDEMPOTENCY_RECORDS {
            if !self.prune_one_terminal() {
                return Err(RegistryError::Capacity);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    fn ensure_followup_capacity(&mut self) -> Result<(), RegistryError> {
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
        if self.active_slots(&key) + request.members.len() - freed.len() > MAX_ACTIVE_WORKERS_PER_SPACE {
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
            let run_seq = self.take_seq()?;
            members.push(Member {
                id: format!("member-{member_seq}"),
                tab_name: spec.tab_name.clone(),
                provider: spec.provider.clone(),
                fingerprint: spec.fingerprint.clone(),
                task_id: format!("task-{task_seq}"),
                attempt_id: format!("attempt-{attempt_seq}"),
                run_id: format!("run-{run_seq}"),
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
        self.runs.get(run_id).is_some_and(|run| run.control == Control::Human)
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
        let run = self.runs.get_mut(run_id).ok_or(RegistryError::WorkerNotFound)?;
        if run.scope != key {
            return Err(RegistryError::CrossScope);
        }
        if run.worker_revision != expected_revision || run.control != Control::Human {
            return Err(RegistryError::StaleContext);
        }
        run.worker_revision = run.worker_revision.checked_add(1).ok_or(RegistryError::Capacity)?;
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

#[cfg(test)]
mod tests;
