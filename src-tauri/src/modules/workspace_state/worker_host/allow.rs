//! Session allowance and approval mode for worker starts.
//!
//! The allowance lives only in the bound coordinator of one Space. It comes
//! from allowSession over open proposals and never from an agent operation.
use super::super::worker_request::{fingerprint, Member, WORKER_SCOPE};
use super::super::worker_roles::{Approval, Team};
use super::*;
use crate::modules::agent_command;
use crate::modules::web_remote::access::AccessScope;
use tyller_state::settings::Settings;

pub(super) const MAX_AT_ONCE: u32 =
    crate::modules::agent_tasks::MAX_ACTIVE_WORKERS_PER_SPACE as u32;
pub(super) const MAX_TOTAL: u32 = 10;

/// The resolved command of a provider that an allowance remembers. Any saved
/// CLI agent setting that changes it ends the allowance.
pub(super) fn provider_key(settings: &Settings, provider: &str) -> Result<String, String> {
    let agent = agent_command::resolve(settings, provider, WORKER_SCOPE).map_err(|e| e.code())?;
    fingerprint((
        "provider",
        provider,
        &agent.command,
        &agent.program,
        &agent.args,
        &agent.env,
        &agent.brief,
        &agent.model_flag,
    ))
}

pub(super) type Verify<'a> =
    dyn Fn(&CallerProof, &SpaceMeta) -> Result<(String, Permissions), String> + 'a;

#[derive(Clone)]
pub(super) enum CallerProof {
    Desktop(String),
    Browser(AccessScope),
}

impl CallerProof {
    pub(super) fn of(caller: &Caller) -> Self {
        match caller {
            Caller::Desktop(label) => Self::Desktop(label.clone()),
            Caller::Browser(scope) => Self::Browser(scope.clone()),
        }
    }
    pub(super) fn caller(&self) -> Caller {
        match self {
            Self::Desktop(label) => Caller::Desktop(label.clone()),
            Self::Browser(scope) => Caller::Browser(scope.clone()),
        }
    }
}

#[derive(Clone)]
pub(super) struct Allowance {
    pub(super) id: u64,
    /// Provider and encoded (provider key, model) fingerprint of each allowed
    /// proposal's command.
    pub(super) providers: Vec<(String, String)>,
    pub(super) team_revision: u32,
    pub(super) root: String,
    pub(super) at_once: u32,
    pub(super) total: u32,
    pub(super) used: u32,
    /// Starts admitted by this allowance that have not left yet.
    pub(super) active: u32,
    pub(super) caller: CallerProof,
    pub(super) session: String,
    pub(super) rights: Permissions,
}

const MODEL_SEP: char = '\u{1}';

fn encode_allowed(key: &str, model: Option<&str>) -> String {
    format!("{key}{MODEL_SEP}{}", model.unwrap_or_default())
}

fn decode_key(value: &str) -> &str {
    value.split_once(MODEL_SEP).map_or(value, |(key, _)| key)
}

pub(super) fn decode_model(value: &str) -> Option<&str> {
    match value.split_once(MODEL_SEP) {
        Some((_, model)) if !model.is_empty() => Some(model),
        _ => None,
    }
}

impl Allowance {
    pub(super) fn provider_names(&self) -> Vec<String> {
        let mut names = Vec::new();
        for (provider, _) in &self.providers {
            if !names.contains(provider) {
                names.push(provider.clone());
            }
        }
        names
    }
    pub(super) fn json(&self) -> Value {
        json!({
            "atOnce": self.at_once,
            "total": self.total,
            "used": self.used,
            "providers": self.provider_names(),
        })
    }
    pub(super) fn listed(&self) -> impl serde::Serialize + '_ {
        (
            self.id,
            self.at_once,
            self.total,
            self.used,
            self.provider_names(),
        )
    }
    /// Checks that this allowance still fits this Space, settings and caller.
    pub(super) fn validate(
        &self,
        app: &AppHandle,
        meta: &SpaceMeta,
        team: &Team,
        settings: &Settings,
        root: &str,
    ) -> Result<(), String> {
        self.check(meta, team, settings, root, &|proof, meta| {
            proof.caller().context(app, meta)
        })
    }

    pub(super) fn check(
        &self,
        meta: &SpaceMeta,
        team: &Team,
        settings: &Settings,
        root: &str,
        verify: &Verify<'_>,
    ) -> Result<(), String> {
        if team.approval_mode() != Approval::Ask {
            return Err("approval_mode".into());
        }
        if self.team_revision != team.revision {
            return Err("team_revision".into());
        }
        if self.root != root {
            return Err("root".into());
        }
        for (provider, known) in &self.providers {
            match provider_key(settings, provider) {
                Ok(key) if key == decode_key(known) => {}
                _ => return Err("provider_command".into()),
            }
        }
        let (session, rights) = verify(&self.caller, meta).map_err(|_| "caller".to_owned())?;
        if session != self.session {
            return Err("caller_session".into());
        }
        for permission in [
            Permission::Assign,
            Permission::Approve,
            Permission::Takeover,
            Permission::Stop,
        ] {
            if self.rights.allows(permission) && !rights.allows(permission) {
                return Err("caller_rights".into());
            }
        }
        if !may_allow(rights) {
            return Err("caller_rights".into());
        }
        Ok(())
    }
    pub(super) fn admits(&self, provider: &str, model: Option<&str>) -> Result<(), &'static str> {
        if !self.providers.iter().any(|(p, _)| p == provider) {
            return Err("provider");
        }
        if !self
            .providers
            .iter()
            .any(|(p, known)| p == provider && decode_model(known) == model)
        {
            return Err("model");
        }
        if self.used >= self.total {
            return Err("total");
        }
        if self.active >= self.at_once {
            return Err("at_once");
        }
        Ok(())
    }
}

#[cfg(test)]
pub(super) fn allows_model_entry(
    settings: &Settings,
    provider: &str,
    model: Option<&str>,
) -> Result<(String, String), String> {
    let key = provider_key(settings, provider)?;
    Ok((provider.to_owned(), encode_allowed(&key, model)))
}

/// Checks the commands the person saw against the resolved ones now. Any
/// difference or unequal lengths allows nothing and answers stale_context.
pub(super) fn allow_providers(
    ids: &[String],
    commands: &[String],
    members: &[&Member],
    settings: &Settings,
) -> Result<Vec<(String, String)>, String> {
    if ids.len() != commands.len() || ids.len() != members.len() {
        return Err("stale_context".into());
    }
    let mut providers: Vec<(String, String)> = Vec::new();
    for (command, member) in commands.iter().zip(members) {
        let resolved = super::super::worker_request::display_command(settings, &member.provider);
        if resolved.as_deref() != Some(command.as_str()) {
            return Err("stale_context".into());
        }
        let key = provider_key(settings, &member.provider)?;
        if !providers.iter().any(|(p, known)| {
            p == &member.provider && decode_model(known) == member.model.as_deref()
        }) {
            providers.push((
                member.provider.clone(),
                encode_allowed(&key, member.model.as_deref()),
            ));
        }
    }
    Ok(providers)
}

pub(super) fn may_allow(permissions: Permissions) -> bool {
    permissions.allows(Permission::Assign) && permissions.allows(Permission::Approve)
}

pub(super) fn may_end_allow(permissions: Permissions) -> bool {
    permissions.allows(Permission::Assign) || permissions.allows(Permission::Approve)
}

pub(super) fn may_set_approval(manage: bool, permissions: Permissions) -> bool {
    manage && may_allow(permissions)
}

/// A worker this coordinator started itself (host authority), still healthy
/// and never taken over by a person. A worker a person started or took over
/// is not ours, also after it was returned.
pub(super) fn own_worker(
    run: &Live,
    owner: &Owner,
    space: &str,
    epoch: u64,
    host_session: &str,
) -> bool {
    run.space == space
        && run.coordinator.as_ref() == Some(owner)
        && run.epoch == epoch
        && run.owner_session == host_session
        && !run.manual
        && !run.taken_over
        && !run.hidden
}

/// Whether a stop goes without asking: with Always allow it does, whoever started
/// the worker, but never while a person has it.
pub(super) fn auto_stop(
    approval: Approval,
    run: &Live,
    owner: &Owner,
    space: &str,
    epoch: u64,
) -> bool {
    approval == Approval::Always
        && run.space == space
        && run.coordinator.as_ref() == Some(owner)
        && run.epoch == epoch
        && !run.manual
        && !run.hidden
}

/// The 4-worker limit of a Space and activation, counted from live runs. A
/// finished or taken-over worker that is still open holds its slot until it
/// exits or is stopped.
pub(super) fn at_capacity(live: &HashMap<String, Live>, space: &str, epoch: u64) -> bool {
    free_slots(live, space, epoch) == 0
}

pub(super) fn free_slots(live: &HashMap<String, Live>, space: &str, epoch: u64) -> usize {
    let running = live
        .values()
        .filter(|r| r.space == space && r.epoch == epoch)
        .count();
    crate::modules::agent_tasks::MAX_ACTIVE_WORKERS_PER_SPACE.saturating_sub(running)
}

/// Whether a finished worker of this coordinator holds a slot, so that waiting
/// alone can never free one. Its next task needs no click with Always allow.
pub(super) fn finished_own(
    live: &HashMap<String, Live>,
    owner: &Owner,
    space: &str,
    epoch: u64,
) -> bool {
    live.values().any(|run| {
        auto_stop(Approval::Always, run, owner, space, epoch)
            && !run.taken_over
            && run.report_state.as_deref() != Some("question")
            && (run.report.is_some() || run.complete || run.report_state.as_deref() == Some("done"))
    })
}

pub(super) fn worker_limit(owner: &Owner, finished: bool, cli: Option<&str>) -> Value {
    if !matches!(owner, Owner::Bot(..)) {
        return limit_reached(finished, cli);
    }
    let advice = if finished {
        "Four workers are open. Use agent_assign for a finished worker."
    } else {
        "Four workers are running. Report the limit and end this turn."
    };
    json!({"status":"limit_reached","advice":advice})
}

pub(super) fn limit_reached(finished_own: bool, cli: Option<&str>) -> Value {
    let program = crate::modules::agent_adapters::reach::program(cli);
    let advice = if finished_own {
        format!(
            "Four workers are already open, and at least one has finished. Give it this task with \
             agent_assign, or run `{program} agent assign --tab <name> --brief <text> --request-id <id>` \
             on the command line. For another agent, use agent_stop, or the \
             same program with `agent stop --tab <name> --request-id <id>`, to end a finished worker, then \
             try again."
        )
    } else {
        format!(
            "Four workers are already running. Use agent_wait, or run `{program} agent wait` on the \
             command line, and try again."
        )
    };
    json!({
        "status": "limit_reached",
        "advice": advice,
    })
}

pub(super) fn log_allow_start(space: &str, allow: &Allowance) {
    log::info!(
        "workers: session allowance started space={} atOnce={} total={} providers={:?}",
        space,
        allow.at_once,
        allow.total,
        allow.provider_names()
    );
}

pub(super) fn log_allow_end(space: &str, id: u64, reason: &str) {
    log::info!("workers: session allowance ended space={space} id={id} reason={reason}");
}

pub(super) fn auto_start_line(space: &str, provider: &str, allow_id: Option<u64>) -> String {
    format!("workers: started without a click space={space} provider={provider} allow={allow_id:?}")
}

pub(super) fn log_auto_start(space: &str, provider: &str, allow_id: Option<u64>) {
    log::info!("{}", auto_start_line(space, provider, allow_id));
}

pub(super) fn log_auto_stop(space: &str, provider: &str) {
    log::info!("workers: stopped without a click space={space} provider={provider}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limit_advice_quotes_the_bundled_cli_path_and_uses_bare_tyller_only_without_one() {
        let cli = "/opt/tyller bin/tyller-cli";
        let quoted = serde_json::to_string(cli).unwrap();
        let stop = limit_reached(true, Some(cli));
        let advice = stop["advice"].as_str().unwrap();
        assert!(
            advice.contains("same program with `agent stop --tab"),
            "{advice}"
        );
        let assign = advice
            .find(&format!("run `{quoted} agent assign --tab"))
            .unwrap();
        assert!(
            assign < advice.find("agent stop").unwrap(),
            "the free worker first: {advice}"
        );
        assert_eq!(advice.matches(cli).count(), 1, "{advice}");
        let wait = limit_reached(false, Some(cli));
        let advice = wait["advice"].as_str().unwrap();
        assert!(
            advice.contains(&format!("run `{quoted} agent wait`")),
            "{advice}"
        );
        let bare = limit_reached(false, None);
        assert_eq!(
            bare["advice"],
            "Four workers are already running. Use agent_wait, or run `tyller agent wait` on the command line, and try again."
        );
    }

    #[test]
    fn allow_session_commands_must_match_what_the_list_showed() {
        let settings = super::super::super::worker_request::tests::settings("--search");
        let changed = super::super::super::worker_request::tests::settings("--yolo");
        let member = Member {
            provider: "codex".into(),
            tab_name: "a".into(),
            ..Default::default()
        };
        let shown = super::super::worker_request::display_command(&settings, "codex").unwrap();
        let ids = vec!["p1".to_owned()];
        let commands = vec![shown.clone()];
        let providers = allow_providers(&ids, &commands, &[&member], &settings).unwrap();
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].0, "codex");
        // The command changed after the list: stale_context and nothing allowed.
        let stale = allow_providers(&ids, &commands, &[&member], &changed).unwrap_err();
        assert_eq!(stale, "stale_context");
        let wrong = allow_providers(&ids, &["other".into()], &[&member], &settings).unwrap_err();
        assert_eq!(wrong, "stale_context");
        let short = allow_providers(&ids, &[], &[&member], &settings).unwrap_err();
        assert_eq!(short, "stale_context");
        let long =
            allow_providers(&ids, &[shown.clone(), shown], &[&member], &settings).unwrap_err();
        assert_eq!(long, "stale_context");
    }
}
