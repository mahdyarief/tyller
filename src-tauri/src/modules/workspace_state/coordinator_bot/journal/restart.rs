use super::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
enum Sender {
    Desktop(String),
    Device(String, u64),
}

// Only the private queued record carries the authorization coordinates.
#[derive(Serialize, Deserialize)]
pub struct Origin {
    computer: Option<String>,
    activation: u64,
    generation: u64,
    sender: Sender,
}

fn computer() -> Option<String> {
    static ID: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let id = std::fs::read_to_string("/etc/machine-id").ok()?;
        let id = id.trim();
        (id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| fingerprint(("coordinator", id)).ok())
            .flatten()
    })
    .clone()
}

impl Origin {
    pub(super) fn encode(c: &Context, generation: u64) -> Result<String, String> {
        let sender = match &c.caller {
            Caller::Desktop(label) => Sender::Desktop(label.clone()),
            Caller::Browser(s) => Sender::Device(s.device_id.clone(), s.grant_epoch),
        };
        serde_json::to_string(&Self {
            computer: computer(),
            activation: c.activation,
            generation,
            sender,
        })
        .map_err(|_| ERROR.into())
    }

    pub fn caller(self, change: &ChatChanged, space: &SpaceKey, local: bool) -> Option<Caller> {
        if self.generation != change.generation
            || self.activation != change.activation_epoch
            || (local && (self.computer.is_none() || self.computer != computer()))
        {
            return None;
        }
        Some(match self.sender {
            Sender::Desktop(label) => Caller::Desktop(label),
            Sender::Device(device_id, grant_epoch) => {
                Caller::Browser(crate::modules::web_remote::access::AccessScope {
                    device_id,
                    grant_epoch,
                    space_ids: [space.id.clone()].into(),
                    tab: String::new(),
                    session_id: String::new(),
                    document_id: String::new(),
                })
            }
        })
    }
}

#[derive(Default, Clone)]
pub struct Break {
    pub turn: String,
    pub automatic: bool,
    pub seq: u64,
    pub reason: Option<String>,
}

#[derive(Default)]
pub(super) struct History {
    pub interrupted: Vec<Break>,
    pub stopping: std::collections::HashSet<String>,
    claimed: std::collections::HashSet<String>,
    direct: HashMap<String, (String, String, bool)>,
    last: HashMap<String, u64>,
    queued: HashMap<String, (u64, Option<String>, u64)>,
}

impl Conversation {
    pub fn start_at(&mut self, seq: u64, floor: u64, cut: Option<&Break>) {
        let prior = self.interrupted.take();
        self.interrupted = cut.map(|cut| {
            prior
                .filter(|(turn, _)| turn == &cut.turn)
                .unwrap_or_else(|| (cut.turn.clone(), floor))
        });
        self.start = seq;
    }
}

impl History {
    pub(super) fn permits(
        &self,
        state: TurnState,
        next: TurnState,
        reason: Option<&str>,
        turn: &str,
    ) -> bool {
        match (next, reason) {
            (TurnState::Running, Some("continuing")) => {
                state == TurnState::Uncertain && self.interrupted.iter().any(|cut| cut.turn == turn)
            }
            (TurnState::Uncertain, Some("image_unavailable")) => {
                state == TurnState::Uncertain
                    && self
                        .interrupted
                        .iter()
                        .any(|cut| cut.turn == turn && cut.automatic)
            }
            (TurnState::Running, Some("stopping")) => state == TurnState::Running,
            _ => false,
        }
    }
    pub(super) fn track(&mut self, r: &ChatRecord, choices: &Choices, routes: &chats::Routes) {
        use TurnState::*;
        if matches!(r.item, ChatItem::EngineChanged { .. }) {
            self.interrupted.clear();
        }
        if let (Some(turn), ChatItem::Tool { name, summary, .. }, Some((phase, id))) = (
            &r.turn,
            &r.item,
            r.request.as_deref().and_then(|v| v.split_once('/')),
        ) {
            match phase {
                "review" | "starting" => {
                    self.direct.insert(
                        id.into(),
                        (turn.clone(), format!("{name} {summary}"), phase == "review"),
                    );
                }
                "finished" => {
                    self.direct.remove(id);
                }
                _ => (),
            }
        }
        let (Some(turn), ChatItem::Turn { state, reason, .. }) = (&r.turn, &r.item) else {
            return;
        };
        match state {
            Queued => {
                self.queued.insert(
                    turn.clone(),
                    (r.seq, choices.effort.clone(), choices.revision),
                );
            }
            Running => {
                self.interrupted.retain(|cut| cut.turn != *turn);
                if reason.as_deref() == Some("stopping") {
                    self.stopping.insert(turn.clone());
                } else {
                    self.stopping.remove(turn);
                }
                if matches!(reason.as_deref(), Some("continuing" | "handover")) {
                    self.claimed.insert(turn.clone());
                }
            }
            Uncertain => {
                self.interrupted.retain(|cut| cut.turn != *turn);
                if reason.as_deref() == Some("image_unavailable") {
                    self.interrupted.push(Break {
                        turn: turn.clone(),
                        seq: r.seq,
                        reason: reason.clone(),
                        automatic: false,
                    });
                    return;
                }
                let repeated = self
                    .last
                    .insert(routes.turn(turn).into(), r.timestamp_ms)
                    .is_some_and(|t| r.timestamp_ms.saturating_sub(t) < 600_000);
                self.interrupted.push(Break {
                    turn: turn.clone(),
                    seq: r.seq,
                    reason: reason.clone(),
                    automatic: !repeated
                        && !self.claimed.contains(turn)
                        && !self.stopping.contains(turn)
                        && !self
                            .direct
                            .values()
                            .any(|(t, _, review)| t == turn && *review)
                        && (r.source == "restart"
                            || matches!(
                                reason.as_deref(),
                                Some("engine_exit" | "engine_silent" | "restart")
                            )),
                });
            }
            AwaitingApproval => {
                self.stopping.insert(turn.clone());
            }
            _ => {
                self.claimed.remove(turn);
                self.stopping.remove(turn);
                self.queued.remove(turn);
            }
        }
    }
}

pub struct Saved {
    pub effort: Option<String>,
    pub choice_revision: u64,
    pub origin: Option<Origin>,
    pub record: ChatRecord,
    pub effects: Vec<String>,
    pub tracking: bool,
}

impl Writer {
    pub(super) fn saved(&self, turn: &str) -> Result<Option<Saved>, String> {
        let Some((end, effort, revision)) = self.index.restart.queued.get(turn) else {
            return Ok(None);
        };
        let read = |seq: &u64| {
            self.disk
                .read(*self.index.positions.get(seq).ok_or(ERROR)?)
                .map_err(|_| ERROR.to_string())
        };
        let q = read(end)?;
        let Some(request) = q.request else {
            return Ok(None);
        };
        let (_, _, seq) = self.index.requests.get(&request).ok_or(ERROR)?;
        let mut record = read(seq)?;
        if record.turn.as_deref() != Some(turn) {
            return Err(ERROR.into());
        }
        let ChatItem::User { text, .. } = &mut record.item else {
            return Err(ERROR.into());
        };
        for n in seq + 1..*end {
            let ChatItem::User { text: part, .. } = read(&n)?.item else {
                return Err(ERROR.into());
            };
            text.push_str(&part);
        }
        let origin = match q.item {
            ChatItem::Turn {
                reason: Some(s), ..
            } => serde_json::from_str(&s).ok(),
            _ => None,
        };
        let effects = self
            .index
            .effects
            .get(turn)
            .into_iter()
            .flatten()
            .filter(|op| !op.ends_with("_turn"))
            .chain(
                self.index
                    .restart
                    .direct
                    .values()
                    .filter(|(t, _, review)| t == turn && !review)
                    .map(|(_, target, _)| target),
            )
            .cloned()
            .collect();
        Ok(Some(Saved {
            effort: effort.clone(),
            choice_revision: *revision,
            origin,
            record,
            effects,
            tracking: self
                .index
                .effects
                .get(turn)
                .is_some_and(|ops| ops.iter().any(|op| op == TRACK)),
        }))
    }
}

impl Index {
    pub(super) fn retire_previous(&mut self, r: &ChatRecord) {
        // A turnless owner decision leaves the uncertain record and receipts
        // intact. It only retires the ability to resume this particular turn.
        if let Some(turn) = r.source.strip_prefix("end_reply/") {
            if r.turn.is_none() && matches!(r.item, ChatItem::Worker { task: None, .. }) {
                self.restart.interrupted.retain(|b| b.turn != turn);
                self.restart.queued.remove(turn);
                self.pending_rows.remove(turn);
            }
        }
        // A stop or an approval changes the state of a live turn. Neither
        // supersedes an unrelated decision that moved into the same chat.
        let fresh = matches!(
            r.item,
            ChatItem::Turn {
                state: TurnState::Running,
                ..
            }
        ) && r.turn.as_ref().is_some_and(|turn| {
            matches!(
                self.states.get(turn),
                Some(TurnState::Accepted | TurnState::Queued)
            )
        });
        if matches!(r.item, ChatItem::EngineChanged { .. }) || fresh {
            for cut in &self.restart.interrupted {
                if r.turn.as_ref().is_none_or(|t| {
                    t != &cut.turn && self.routes.turn(t) == self.routes.turn(&cut.turn)
                }) {
                    self.pending_rows.remove(&cut.turn);
                }
            }
        }
        let Some(turn) = &r.turn else { return };
        if fresh {
            self.restart
                .interrupted
                .retain(|cut| self.routes.turn(&cut.turn) != self.routes.turn(turn));
        }
    }

    pub(super) fn valid_change(&self, r: &ChatRecord) -> bool {
        if let ChatItem::Choice { pending, .. } = r.item {
            return r.turn.is_none()
                && r.request.is_none()
                && r.source == "host"
                && (pending
                    || (self.active.is_none()
                        && self.queued.is_empty()
                        && self.engine.unwrap_or(registry::DEFAULT) == r.engine
                        && self.generation < u64::MAX));
        }
        if matches!(r.item, ChatItem::NewConversation) {
            return r.turn.is_none()
                && r.request.is_none()
                && r.source == "you"
                && self.active.is_none()
                && self.queued.is_empty();
        }
        if let ChatItem::EngineChanged { generation, .. } = r.item {
            return self.active.is_none()
                && self.queued.is_empty()
                && self.generation.checked_add(1) == Some(generation);
        }
        false
    }
}

pub(in super::super) const TRACK: &str = "track_turn";

// An interrupted turn cannot start another effect. Save a standalone host
// notice readable by previous versions and expose it as the usual receipt.
pub(in super::super) fn tracked(
    j: &mut dyn Journal,
    user: ChatRecord,
    task: u32,
) -> Result<(), String> {
    let turn = user.turn.as_deref().ok_or(ERROR)?;
    let notice = ChatRecord {
        source: format!("{TRACK}/{turn}"),
        turn: None,
        request: None,
        item: ChatItem::Worker {
            run: String::new(),
            task: Some(task.to_string()),
            summary: format!("Tracked as #{task}"),
        },
        ..user
    };
    j.append(notice, Durability::Sync).map(|_| ())
}

pub(super) fn show_tracking(r: &mut ChatRecord) {
    let ChatItem::Worker {
        task: Some(task),
        run,
        ..
    } = &r.item
    else {
        return;
    };
    let Some(turn) = r.source.strip_prefix("track_turn/") else {
        return;
    };
    let Ok(task) = task.parse::<u32>() else {
        return;
    };
    if !run.is_empty() || r.turn.is_some() || turn.is_empty() {
        return;
    }
    r.turn = Some(turn.to_owned());
    r.source = "bot".into();
    r.item = ChatItem::EffectEnded {
        operation: TRACK.into(),
        success: true,
        receipt: Some(serde_json::json!({"task":task,"auto":true}).to_string()),
    };
}
