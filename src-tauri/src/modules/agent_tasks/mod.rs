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

mod batch;
mod bookkeeping;
mod run;
mod validate;

use batch::*;
use bookkeeping::*;
use run::*;

#[cfg(test)]
mod tests;
