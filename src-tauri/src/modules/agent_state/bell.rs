use super::*;
use tyller_state::agents::policy::{NotificationGroup, NotificationKind};

/// The version shown when the owner clicked. A Space or task may reuse
/// its bell slot. Never echo the title, plan or question text to dismiss it.
#[derive(Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkVersion {
    space_id: String,
    activation_epoch: u64,
    chat_id: Option<String>,
    task: Option<u32>,
    revision: u64,
    kind: NotificationKind,
    question_revision: Option<u64>,
    leaf_id: Option<u32>,
    at: u64,
}
impl WorkVersion {
    fn matches(&self, row: &WorkNotice) -> bool {
        row.space_id == self.space_id
            && row.activation_epoch == self.activation_epoch
            && row.task == self.task
            && row.revision == self.revision
            && row.chat_id.as_deref().unwrap_or("base") == self.chat_id.as_deref().unwrap_or("base")
            && row.kind == self.kind
            && row.question_revision() == self.question_revision
            && row.leaf_id == self.leaf_id
            && (row.leaf_id.is_none() || row.at == self.at)
    }
}

#[derive(Deserialize, Type)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum AgentAcknowledgement {
    Activity {
        #[serde(rename = "ptyIds")]
        pty_ids: Vec<u32>,
    },
    ReadHistory,
    ClearHistory,
    Dismiss {
        id: String,
    },
    /// Older pages also sent Dismiss automatically. Reserve it for terminal rows.
    DismissWork {
        id: String,
        version: WorkVersion,
    },
    /// An automatic read can arrive after the same bell slot has been reused.
    SeenWork {
        id: String,
        #[serde(rename = "spaceId")]
        space_id: String,
        #[serde(rename = "activationEpoch")]
        activation_epoch: u64,
        #[serde(rename = "chatId")]
        chat_id: Option<String>,
        task: Option<u32>,
        revision: u64,
    },
    Mute {
        #[serde(rename = "tabId")]
        tab_id: u32,
        #[serde(rename = "leafId")]
        leaf_id: u32,
        muted: bool,
    },
    MuteAgent {
        agent: String,
        muted: bool,
    },
    /// The updates about tasks and the Coordinator, for every Space.
    MuteWork {
        muted: bool,
    },
    Skip,
    Undo {
        token: String,
    },
}

/// What a paired device may see in the bell.
pub(in crate::modules) struct BellScope {
    pub panes: BTreeSet<(u32, u32)>,
    /// The Spaces whose tasks and chat it may follow.
    pub spaces: BTreeSet<String>,
}

impl BellScope {
    fn sees(&self, row: &WorkNotice) -> bool {
        self.spaces.contains(&row.space_id)
    }
}

pub(super) fn allows_pane(scope: &BellScope, line: &AgentNotification) -> bool {
    line.target
        .tab_id
        .is_some_and(|tab| scope.panes.contains(&(tab, line.target.leaf_id)))
}

pub(in crate::modules) fn browser_summary(
    app: &AppHandle,
    label: &str,
    scope: &BellScope,
) -> serde_json::Value {
    let service = app.state::<AgentService>();
    let mut registry = lock_bell(app, &service);
    if registry.notifications.as_mut().unwrap().prune(now_ms()) {
        registry.bell_changed(app, None);
        save_bell_soon(app);
    }
    let away_since = registry
        .windows
        .get(label)
        .and_then(|owner| owner.away.returned_from);
    serde_json::json!(WindowAgents::default().summary(
        registry.notifications.as_ref().unwrap(),
        away_since,
        |line| allows_pane(scope, line),
        |row| scope.sees(row),
    ))
}

pub(in crate::modules) fn browser_acknowledge(
    app: &AppHandle,
    actor: &str,
    scope: &BellScope,
    acknowledgement: AgentAcknowledgement,
) -> Result<Option<String>, String> {
    if matches!(acknowledgement, AgentAcknowledgement::Activity { .. }) {
        return Err("agent activity acknowledgement is only available on the desktop".into());
    }
    acknowledge_bell(
        app,
        actor,
        acknowledgement,
        |line| allows_pane(scope, line),
        |row| scope.sees(row),
    )
}

pub(super) fn apply_bell_action(
    bell: &mut NotificationState,
    actor: &str,
    acknowledgement: AgentAcknowledgement,
    now: u64,
    allows: impl Fn(&AgentNotification) -> bool,
) -> Result<(bool, Option<String>), String> {
    let changed = match acknowledgement {
        AgentAcknowledgement::ReadHistory => bell.mark_read(allows),
        AgentAcknowledgement::ClearHistory => bell.clear(allows),
        AgentAcknowledgement::Dismiss { id } => bell.dismiss(&id, allows),
        AgentAcknowledgement::DismissWork { .. } | AgentAcknowledgement::SeenWork { .. } => false,
        AgentAcknowledgement::Mute {
            tab_id,
            leaf_id,
            muted,
        } => bell.mute(tab_id, leaf_id, muted, now, allows),
        // For every Space, so not limited to the lines `allows` shows.
        AgentAcknowledgement::MuteAgent { agent, muted } => {
            let agent = AgentName::parse(&agent).ok_or("unknown agent")?;
            bell.mute_agent(agent.as_str(), muted)
        }
        AgentAcknowledgement::Skip => {
            let token = bell.skip(actor, undo_token()?, now, allows);
            return Ok((token.is_some(), token));
        }
        AgentAcknowledgement::Undo { token } => {
            if !bell.undo(actor, &token, now, allows) {
                return Err("Skip is no longer available to undo".into());
            }
            true
        }
        AgentAcknowledgement::MuteWork { muted } => bell.mute_work(muted),
        AgentAcknowledgement::Activity { .. } => return Err("invalid bell action".into()),
    };
    Ok((changed, None))
}

fn undo_token() -> Result<String, String> {
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| "Could not create an undo token")?;
    Ok(random.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The same action on the lines of the terminals and the rows of the work.
pub(super) fn apply_action(
    bell: &mut NotificationState,
    actor: &str,
    acknowledgement: AgentAcknowledgement,
    now: u64,
    allows: impl Fn(&AgentNotification) -> bool,
    sees: impl Fn(&WorkNotice) -> bool,
) -> Result<(bool, Option<String>), String> {
    let work = match &acknowledgement {
        AgentAcknowledgement::ReadHistory => bell.mark_work_read(&sees),
        AgentAcknowledgement::ClearHistory => bell.clear_work(&sees),
        AgentAcknowledgement::DismissWork { id, version } => {
            bell.dismiss_work(id, |row| sees(row) && version.matches(row))
        }
        AgentAcknowledgement::SeenWork {
            id,
            space_id,
            activation_epoch,
            chat_id,
            task,
            revision,
        } => bell.dismiss_work(id, |row| {
            sees(row)
                && row.space_id == *space_id
                && row.activation_epoch == *activation_epoch
                && row.task == *task
                && row.chat_id.as_deref().unwrap_or("base") == chat_id.as_deref().unwrap_or("base")
                && row.revision == *revision
                && row.group == NotificationGroup::New
                && row.kind != NotificationKind::Attention
                && row.leaf_id.is_none()
        }),
        _ => false,
    };
    let skip = matches!(acknowledgement, AgentAcknowledgement::Skip);
    let (changed, mut token) = apply_bell_action(bell, actor, acknowledgement, now, allows)?;
    if skip {
        let with = token.clone().map_or_else(undo_token, Ok)?;
        if bell.skip_work(actor, &with, now, sees) {
            token = Some(with);
        }
    }
    Ok((changed || work || token.is_some(), token))
}

pub(super) fn acknowledge_bell(
    app: &AppHandle,
    actor: &str,
    acknowledgement: AgentAcknowledgement,
    allows: impl Fn(&AgentNotification) -> bool,
    sees: impl Fn(&WorkNotice) -> bool,
) -> Result<Option<String>, String> {
    let unmuted = matches!(
        acknowledgement,
        AgentAcknowledgement::MuteWork { muted: false }
    );
    let service = app.state::<AgentService>();
    let now = now_ms();
    let mut registry = lock_bell(app, &service);
    let bell = registry.notifications.as_mut().unwrap();
    let expired = bell.prune(now);
    let result = apply_action(bell, actor, acknowledgement, now, allows, sees);
    let changed = expired || matches!(result, Ok((true, _)));
    if changed {
        registry.bell_changed(app, None);
    }
    drop(registry);
    if changed {
        save_bell(app);
    }
    if unmuted {
        work::read_all(app);
    }
    result.map(|(_, token)| token)
}
