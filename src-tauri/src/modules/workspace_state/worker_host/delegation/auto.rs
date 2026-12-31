//! The checks before a proposal starts without a click.

use super::*;

pub(in super::super::super) struct PendingStart {
    pub(in super::super::super) permit:
        Option<super::super::super::coordinator_bot::grant::AutoPermit>,
    pub(in super::super) space_id: String,
    pub(in super::super) boot_id: String,
    pub(in super::super) activation_epoch: u64,
    pub(in super::super) request_id: String,
    pub(in super::super) proposal_id: String,
    pub(in super::super) digest: String,
    pub(in super::super) member: Member,
    pub(in super::super) owner_key: String,
    pub(in super::super) caller: Caller,
    pub(in super::super) clean_only: bool,
    pub(in super::super) allow_id: Option<u64>,
    pub(in super::super) owner: Owner,
    pub(in super::super) team_revision: u32,
    /// The run of the worker that asked, when it is for a part of its own task.
    pub(in super::super) by: Option<String>,
    /// Its card was open when the owner chose to allow everything, so no turn
    /// waits for it any more.
    pub(in super::super) waited: bool,
    /// The saved switch it belongs to, so no turn has to last until then.
    pub(in super::super) switch: Option<String>,
}

impl PendingStart {
    /// It starts later than the turn that asked for it.
    pub(in super::super) fn outlives_turn(&self) -> bool {
        self.waited || self.switch.is_some()
    }
}

/// Outside Git there is only one folder to work in.
pub(super) fn settle_folder(member: &mut Member, root: &str) {
    use crate::modules::git::task_worktree::placement::outside_git;
    if member.placement.is_none() && member.target.is_none() && outside_git(Path::new(root)) {
        member.placement = Some("shared".into());
    }
}

/// Why a start waits for a person. The code goes to the log, the line to the card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in super::super) enum Asks {
    AskFirst,
    SessionEnded,
    OutsideSession,
    NotClean,
    StartFailed,
}

impl Asks {
    pub(in super::super) fn code(self) -> &'static str {
        match self {
            Self::AskFirst => "ask_first",
            Self::SessionEnded => "session_ended",
            Self::OutsideSession => "outside_session",
            Self::NotClean => "not_clean",
            Self::StartFailed => "start_failed",
        }
    }
    pub(in super::super) fn line(self) -> &'static str {
        match self {
            Self::AskFirst => "Worker approval is set to Ask first.",
            Self::SessionEnded => "What you allowed for this session has ended.",
            Self::OutsideSession => "This is more than you allowed for this session.",
            Self::NotClean => "Only workers in a clean worktree of their own start without asking.",
            Self::StartFailed => "It could not start by itself.",
        }
    }
    pub(in super::super) fn log(self, space: &str, provider: &str, op: &str) {
        let code = self.code();
        log::info!("workers: asks first space={space} provider={provider} op={op} reason={code}");
    }
}

/// Rechecks at Reserve and Approve that the starting context is still the one
/// the decision saw: the same valid coordinator, the same team revision and,
/// for an allowance start, the same allowance.
pub(in super::super) fn auto_guard(
    start: &PendingStart,
    team: &Team,
    valid_coordinator: Option<&Board>,
) -> Result<(), String> {
    let Some(coordinator) = valid_coordinator else {
        return Err("stale_context".into());
    };
    if coordinator.owner != start.owner || team.revision != start.team_revision {
        return Err("stale_context".into());
    }
    if let Some(id) = start.allow_id {
        if coordinator
            .allow
            .as_ref()
            .is_none_or(|allow| allow.id != id)
        {
            return Err("stale_context".into());
        }
    }
    Ok(())
}

pub(in super::super) type VerifyCaller<'a> =
    &'a dyn Fn(&allow::CallerProof, &SpaceMeta) -> Result<(String, Permissions), String>;

pub(in super::super) struct AdmitCtx<'a> {
    pub(in super::super) op: &'a str,
    pub(in super::super) meta: &'a SpaceMeta,
    pub(in super::super) team: &'a Team,
    pub(in super::super) settings: &'a Settings,
    pub(in super::super) root: &'a str,
    pub(in super::super) space_id: &'a str,
    pub(in super::super) boot_id: &'a str,
    pub(in super::super) epoch: u64,
    pub(in super::super) followup_ends_live: bool,
    pub(in super::super) verify: VerifyCaller<'a>,
    pub(in super::super) seq: &'a mut u64,
}

/// The one decision for every call that starts a worker or gives one its next
/// task. With Always allow nothing asks, whoever started the worker before.
/// Otherwise it answers who starts it, and the session allowance it counts in.
fn decide(
    allowance: &mut Option<allow::Allowance>,
    member: &Member,
    ctx: &AdmitCtx<'_>,
    clean_only: bool,
) -> Result<(Caller, Option<u64>), Asks> {
    if ctx.team.approval_mode() == Approval::Always {
        return Ok((Caller::host(ctx.meta), None));
    }
    if clean_only
        && (!matches!(ctx.op, "agent_spawn" | "agent_assign")
            || !ctx.meta.env.is_local()
            || ctx.followup_ends_live)
    {
        return Err(Asks::NotClean);
    }
    // Never bypass the provider, caller or limits of a session allowance.
    let Some(allow) = allowance else {
        return if clean_only {
            Ok((Caller::host(ctx.meta), None))
        } else {
            Err(Asks::AskFirst)
        };
    };
    if let Err(reason) = allow.check(ctx.meta, ctx.team, ctx.settings, ctx.root, ctx.verify) {
        allow::log_allow_end(ctx.space_id, allow.id, &reason);
        *allowance = None;
        return Err(Asks::SessionEnded);
    }
    if member.role.is_some()
        || !member.skills.is_empty()
        || !member.task_skills.is_empty()
        || ctx.followup_ends_live
        || allow
            .admits(&member.provider, member.model.as_deref())
            .is_err()
    {
        return Err(Asks::OutsideSession);
    }
    allow.used = allow.used.saturating_add(1);
    allow.active = allow.active.saturating_add(1);
    Ok((allow.caller.caller(), Some(allow.id)))
}

/// Claims a fresh proposal that starts without a click, and admits the allowance
/// slot before the lock is released so two calls at once cannot pass total or
/// atOnce. A proposal that waits for a person keeps the reason for its card.
pub(in super::super) fn admit_auto(
    c: &mut Board,
    proposal_id: &str,
    ctx: AdmitCtx<'_>,
    now: u64,
) -> Option<PendingStart> {
    let owner = c.owner.clone();
    let proposal = c.proposals.get_mut(proposal_id)?;
    if !proposal.current(ctx.team, now) {
        return None;
    }
    let mut member = proposal.member.clone()?;
    let digest = proposal.digest.clone();
    let clean_only =
        ctx.settings.auto_approve_worker_requests && ctx.team.approval_mode() == Approval::Ask;
    let (caller, allow_id) = match decide(&mut c.allow, &member, &ctx, clean_only) {
        Ok(admitted) => admitted,
        Err(why) => {
            proposal.why = Some(why);
            why.log(ctx.space_id, &member.provider, ctx.op);
            return None;
        }
    };
    let reason = match (allow_id, clean_only) {
        (Some(_), _) => "session",
        (None, true) => "clean_worktree",
        (None, false) => "always",
    };
    log::info!(
        "workers: starts by itself space={} provider={} op={} reason={reason}",
        ctx.space_id,
        member.provider,
        ctx.op
    );
    let proposal = c.proposals.get_mut(proposal_id)?;
    proposal.member.take()?;
    // Nobody is asked here.
    if allow_id.is_none() && !clean_only {
        settle_folder(&mut member, ctx.root);
    }
    *ctx.seq = ctx.seq.saturating_add(1);
    let n = *ctx.seq;
    Some(PendingStart {
        permit: None,
        space_id: ctx.space_id.to_owned(),
        boot_id: ctx.boot_id.to_owned(),
        activation_epoch: ctx.epoch,
        request_id: format!("auto-{n}"),
        proposal_id: proposal_id.to_owned(),
        digest,
        member,
        owner_key: format!("auto-session-{n}"),
        caller,
        clean_only,
        allow_id,
        owner,
        team_revision: ctx.team.revision,
        by: None,
        waited: false,
        switch: None,
    })
}
