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
    pub(in super::super) host_session: String,
    /// The run of the worker that asked, when it is for a part of its own task.
    pub(in super::super) by: Option<String>,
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
    /// A follow-up to a worker this host started itself, not by a person.
    pub(in super::super) followup_own: bool,
    pub(in super::super) verify: VerifyCaller<'a>,
    pub(in super::super) seq: &'a mut u64,
}

/// Decides whether a fresh proposal starts without a click. It claims the
/// proposal only when it fits, and admits the allowance slot before the lock
/// is released so two calls at once cannot pass total or atOnce.
pub(in super::super) fn admit_auto(
    c: &mut Board,
    proposal_id: &str,
    ctx: AdmitCtx<'_>,
    now: u64,
) -> Option<PendingStart> {
    let owner = c.owner.clone();
    let proposal = c.proposals.get(proposal_id)?;
    if !proposal.current(ctx.team, now) {
        return None;
    }
    let mut member = proposal.member.clone()?;
    let digest = proposal.digest.clone();
    let clean_only = ctx.settings.auto_approve_worker_requests
        && !(matches!(owner, Owner::Bot(..)) && ctx.team.full_access());
    if clean_only
        && (!matches!(ctx.op, "agent_spawn" | "agent_assign")
            || !ctx.meta.env.is_local()
            || ctx.followup_ends_live)
    {
        return None;
    }
    let (caller, allow_id) = match ctx.team.approval_mode() {
        Approval::Always => {
            if member.origin.is_some() && !ctx.followup_own {
                return None;
            }
            (Caller::host(ctx.meta), None)
        }
        // Never bypass the provider, caller or limits of a session allowance.
        Approval::Ask if clean_only && c.allow.is_none() => (Caller::host(ctx.meta), None),
        Approval::Ask => {
            let allow = c.allow.as_ref()?;
            let checked = allow
                .check(ctx.meta, ctx.team, ctx.settings, ctx.root, ctx.verify)
                .map(|_| allow.id);
            let id = match checked {
                Ok(id) => id,
                Err(reason) => {
                    if let Some(allow) = c.allow.take() {
                        allow::log_allow_end(ctx.space_id, allow.id, &reason);
                    }
                    return None;
                }
            };
            if member.role.is_some()
                || !member.skills.is_empty()
                || !member.task_skills.is_empty()
                || ctx.followup_ends_live
            {
                return None;
            }
            let caller = {
                let allow = c.allow.as_mut()?;
                if allow.id != id
                    || allow
                        .admits(&member.provider, member.model.as_deref())
                        .is_err()
                {
                    return None;
                }
                let caller = allow.caller.caller();
                allow.used = allow.used.saturating_add(1);
                allow.active = allow.active.saturating_add(1);
                caller
            };
            (caller, Some(id))
        }
    };
    let proposal = c.proposals.get_mut(proposal_id)?;
    proposal.member.take()?;
    // Nobody is asked here, and outside Git there is only one folder to work in.
    if allow_id.is_none()
        && !clean_only
        && member.placement.is_none()
        && member.target.is_none()
        && crate::modules::git::task_worktree::placement::outside_git(Path::new(ctx.root))
    {
        member.placement = Some("shared".into());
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
        host_session: Caller::host_session(ctx.meta).unwrap_or_default(),
        by: None,
    })
}
