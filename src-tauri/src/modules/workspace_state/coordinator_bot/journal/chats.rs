//! Rebuild routing from the same synced log that holds the turns. A handoff is
//! one host notice, readable by older versions. No task file, worker grant,
//! wake cursor or message needs rewriting at the handoff boundary.
use super::*;

pub const BASE: &str = "base";
const MARK: &str = "chat/";
const MAX_CHATS: usize = 128;
const STALE: &str = "stale_context";

#[derive(Clone, Default)]
struct Room {
    target: Option<(String, u64)>,
    floor: u64,
    latest: Option<TurnState>,
}

#[derive(Clone)]
pub struct Routes {
    revision: u64,
    home: String,
    latest_turn: Option<String>,
    rooms: Vec<(String, Room)>,
    tasks: BTreeMap<u32, String>,
    // Only turns in flight at an archive boundary change destination.
    moved: HashMap<String, String>,
}

impl Default for Routes {
    fn default() -> Self {
        Self {
            revision: 0,
            home: BASE.into(),
            latest_turn: None,
            rooms: vec![(BASE.into(), Room::default())],
            tasks: BTreeMap::new(),
            moved: HashMap::new(),
        }
    }
}

pub fn origin(turn: &str) -> &str {
    turn.split_once('.')
        .filter(|(id, suffix)| valid(id) && suffix.len() == 32)
        .map_or(BASE, |(id, _)| id)
}

fn valid(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|v| v.is_ascii_hexdigit())
}

impl Routes {
    fn number(&self, id: &str) -> Option<u8> {
        self.rooms
            .iter()
            .position(|(s, _)| s == id)
            .and_then(|i| i.try_into().ok())
    }

    fn room(&self, id: &str) -> Option<&Room> {
        self.rooms
            .iter()
            .find(|(name, _)| name == id)
            .map(|(_, room)| room)
    }

    pub fn exists(&self, id: &str) -> bool {
        self.room(id).is_some()
    }
    pub fn many(&self) -> bool {
        self.rooms.len() > 1
    }

    pub fn active(&self, id: &str) -> bool {
        self.room(id).is_some_and(|r| r.target.is_none())
    }

    pub fn latest(&self) -> &str {
        self.latest_turn
            .as_deref()
            .map_or(self.home(), |t| self.turn(t))
    }

    pub fn home(&self) -> &str {
        &self.home
    }

    pub fn floor(&self, chat: &str) -> u64 {
        self.room(chat).map_or(0, |r| r.floor)
    }

    pub fn turn<'a>(&'a self, turn: &'a str) -> &'a str {
        self.moved
            .get(turn)
            .map_or_else(|| origin(turn), String::as_str)
    }

    fn at<'a>(&'a self, mut id: &'a str, seq: u64) -> &'a str {
        while let Some((next, since)) = self.room(id).and_then(|room| room.target.as_ref()) {
            if *since >= seq {
                break;
            }
            id = next;
        }
        id
    }

    fn task_at(&self, task: u32, seq: u64) -> &str {
        self.at(self.tasks.get(&task).map_or(BASE, String::as_str), seq)
    }

    pub fn task(&self, task: u32) -> &str {
        self.task_at(task, u64::MAX)
    }

    pub fn destination(&self, r: &ChatRecord) -> &str {
        if let Some(t) = r
            .turn
            .as_deref()
            .or_else(|| r.source.strip_prefix("track_turn/"))
        {
            let id = self.turn(t);
            return self
                .rooms
                .iter()
                .find(|(name, _)| name == id)
                .map_or(BASE, |(name, _)| name);
        }
        let task = match &r.item {
            ChatItem::Closed(closure) => Some(closure.task),
            ChatItem::Worker { task, .. } => task.as_deref().and_then(|n| n.parse().ok()),
            _ => None,
        };
        if let Some(task) = task {
            return self.task_at(task, r.seq);
        }
        if let Some((_, id)) = r.source.strip_prefix(MARK).and_then(|s| s.rsplit_once('/')) {
            return self
                .rooms
                .iter()
                .find(|(name, _)| name == id)
                .map_or(BASE, |(name, _)| name);
        }
        self.at(BASE, r.seq)
    }

    pub fn edit(
        &self,
        chat: &str,
        action: &ChatAction,
    ) -> Result<(String, String, String), String> {
        if !self.active(chat) {
            return Err(STALE.into());
        }
        let (revision, source, text, to) = match action {
            ChatAction::CreateChat { revision } => {
                if self.rooms.len() >= MAX_CHATS {
                    return Err("chat_limit".into());
                }
                let mut bytes = [0; 16];
                getrandom::fill(&mut bytes).map_err(|_| ERROR)?;
                let id = format!("{:032x}", u128::from_be_bytes(bytes));
                (
                    *revision,
                    format!("chat/new/{id}"),
                    "Conversation started",
                    id,
                )
            }
            ChatAction::HandoffChat { revision, target }
                if target != chat && self.active(target) =>
            {
                (
                    *revision,
                    format!("chat/move/{chat}/{target}"),
                    "Open work moved here",
                    target.clone(),
                )
            }
            ChatAction::MakeHome { revision } => (
                *revision,
                format!("chat/home/{chat}"),
                "Home conversation",
                chat.to_owned(),
            ),
            _ => return Err(STALE.into()),
        };
        if revision != self.revision {
            return Err(STALE.into());
        }
        Ok((source, text.into(), to))
    }

    pub(super) fn valid_marker(&self, r: &ChatRecord) -> bool {
        if !matches!(r.item, ChatItem::Worker { task: None, ref run, .. } if run.is_empty())
            || r.turn.is_some()
            || r.request.is_some()
        {
            return false;
        }
        match r.source.split('/').collect::<Vec<_>>().as_slice() {
            ["chat", "new", id] => {
                self.rooms.len() < MAX_CHATS && valid(id) && self.room(id).is_none()
            }
            ["chat", "home" | "clear", id] => self.active(id),
            ["chat", "move", from, to] => from != to && self.active(from) && self.active(to),
            _ => false,
        }
    }

    pub(super) fn track(&mut self, r: &ChatRecord, pending: impl Iterator<Item = String>) {
        if r.source.starts_with(MARK) {
            match r.source.split('/').collect::<Vec<_>>().as_slice() {
                ["chat", "new", id] => self.rooms.push((id.to_string(), Room::default())),
                ["chat", "home", id] => self.home = id.to_string(),
                ["chat", "move", from, to] => {
                    for t in pending {
                        if self.turn(&t) == *from {
                            self.moved.insert(t, to.to_string());
                        }
                    }
                    if self.home == *from {
                        self.home = to.to_string();
                    }
                    if let Some((_, room)) = self.rooms.iter_mut().find(|(s, _)| s == from) {
                        room.target = Some((to.to_string(), r.seq));
                        room.latest = None;
                    }
                }
                ["chat", "clear", id] => {
                    if let Some((_, room)) = self.rooms.iter_mut().find(|(s, _)| s == id) {
                        room.floor = r.seq;
                    }
                    return;
                }
                _ => return,
            }
            self.revision = r.seq;
            return;
        }
        if let ChatItem::Closed(c) = &r.item {
            if let Some(link) = &c.follow_up {
                let id = self.task(c.task).to_owned();
                self.tasks.entry(link.task).or_insert(id);
            }
        }
        let Some(turn) = r
            .turn
            .as_deref()
            .or_else(|| r.source.strip_prefix("track_turn/"))
        else {
            return;
        };
        if let ChatItem::Turn { state, .. } = r.item {
            self.latest_turn = Some(turn.to_owned());
            let chat = self
                .moved
                .get(turn)
                .map_or_else(|| origin(turn), String::as_str);
            if let Some((_, room)) = self.rooms.iter_mut().find(|(s, _)| s == chat) {
                room.latest = Some(state);
            }
        }
        let task = match &r.item {
            ChatItem::EffectEnded {
                success: true,
                receipt: Some(data),
                ..
            } => serde_json::from_str::<serde_json::Value>(data)
                .ok()
                .filter(|v| v["status"] != "failed")
                .and_then(|v| u32::try_from(v["task"].as_u64()?).ok()),
            ChatItem::Worker {
                task: Some(task), ..
            } => task.parse().ok(),
            _ => None,
        };
        if let Some(task) = task {
            self.tasks
                .entry(task)
                .or_insert_with(|| origin(turn).to_owned());
        }
    }

    pub fn list(
        &self,
        chat: &str,
        active: Option<&str>,
        queue: &[String],
    ) -> Result<SpaceChats, String> {
        self.room(chat).ok_or(STALE)?;
        let mut items = vec![];
        for (id, room) in &self.rooms {
            let queued = queue.iter().filter(|t| self.turn(t) == id).count() as u32;
            let state = if active.is_some_and(|turn| self.turn(turn) == id) {
                match room.latest {
                    Some(TurnState::AwaitingApproval) => Some(TurnState::AwaitingApproval),
                    _ => Some(TurnState::Running),
                }
            } else if queued > 0 {
                Some(TurnState::Queued)
            } else {
                room.latest
            };
            items.push(SpaceChat {
                id: id.clone(),
                archived: room.target.is_some(),
                target: room
                    .target
                    .as_ref()
                    .map(|_| self.at(id, u64::MAX).to_owned()),
                queued,
                state,
            });
        }
        let fallback = self.task(0).to_owned();
        let tasks = self
            .tasks
            .keys()
            .filter_map(|id| {
                let chat = self.task(*id);
                (chat != fallback).then(|| (id.to_string(), chat.to_string()))
            })
            .collect();
        Ok(SpaceChats {
            current: chat.into(),
            home: self.home.clone(),
            revision: self.revision,
            items,
            tasks,
            fallback,
        })
    }
}

impl Index {
    // Skip unrelated turns before opening journal segments. Only unfinished turns
    // can move. Turnless task notices still use the sequence-aware task lookup.
    pub(super) fn route(&mut self, r: &ChatRecord, pos: &mut Position) {
        let cut = self.restart.interrupted.iter().map(|b| &b.turn);
        let pending = self
            .active
            .iter()
            .chain(self.queued.iter())
            .chain(cut)
            .cloned();
        Arc::make_mut(&mut self.routes).track(r, pending);
        if r.source.starts_with("chat/move/") {
            for (turn, seqs) in &self.pending_rows {
                let room = self.routes.number(self.routes.turn(turn));
                for seq in seqs {
                    if let Some(old) = self.positions.get_mut(seq) {
                        old.room = room;
                    }
                }
            }
        }
        if matches!(
            r.item,
            ChatItem::EngineChanged { .. }
                | ChatItem::Turn {
                    state: TurnState::Running,
                    ..
                }
        ) {
            if let Some(cut) = &self.restart.interrupted {
                if r.turn.as_ref() != Some(&cut.turn) {
                    self.pending_rows.remove(&cut.turn);
                }
            }
        }
        let Some(turn) = &r.turn else { return };
        pos.room = self.routes.number(self.routes.turn(turn));
        if matches!(
            r.item,
            ChatItem::Turn {
                state: TurnState::Completed | TurnState::Failed | TurnState::Cancelled,
                ..
            }
        ) {
            self.pending_rows.remove(turn);
        } else if matches!(r.item, ChatItem::User { .. }) {
            self.pending_rows
                .entry(turn.clone())
                .or_default()
                .push(r.seq);
        } else if let Some(rows) = self.pending_rows.get_mut(turn) {
            rows.push(r.seq);
        }
    }
}

impl Writer {
    pub(super) fn page_in(
        &self,
        before: Option<u64>,
        chat: Option<&str>,
    ) -> Result<ChatPage, String> {
        let room = chat.and_then(|id| self.index.routes.number(id));
        let mut records = Vec::new();
        let mut next_before = None;
        let mut bytes = 64;
        for (_, pos) in self
            .index
            .positions
            .range(..before.unwrap_or(u64::MAX))
            .rev()
        {
            if room
                .zip(pos.room)
                .is_some_and(|(expected, entry)| expected != entry)
            {
                continue;
            }
            if records.len() == PAGE_RECORDS || bytes + pos.len > PAGE_BYTES {
                next_before = records.last().map(|r: &ChatRecord| r.seq);
                break;
            }
            let mut record = self.disk.read(*pos).map_err(|_| ERROR)?;
            if chat.is_some_and(|id| self.index.routes.destination(&record) != id) {
                continue;
            }
            if record.source.starts_with("chat/clear/") {
                record.item = ChatItem::NewConversation;
            }
            restart::show_tracking(&mut record);
            if let ChatItem::Turn {
                state: TurnState::Queued,
                reason,
                ..
            } = &mut record.item
            {
                *reason = None;
            }
            if record.source == "tool" {
                if let ChatItem::EffectStarted { operation }
                | ChatItem::EffectEnded { operation, .. } = &mut record.item
                {
                    if let Some(n) = operation.find(' ') {
                        operation.truncate(n);
                    }
                }
            }
            if matches!(record.item, ChatItem::Choice { .. }) {
                continue;
            }
            if let (
                Some(turn),
                ChatItem::Assistant {
                    batch: Some(batch), ..
                },
            ) = (&record.turn, &record.item)
            {
                if self.index.latest_answer.get(turn) != Some(batch) {
                    continue;
                }
            }
            bytes += pos.len;
            records.push(record);
        }
        records.reverse();
        Ok(ChatPage {
            records,
            next_before,
        })
    }
}
