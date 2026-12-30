//! The address exists only while admitting an action under the writer lock.
//! Jobs, background work and restored requests always carry their own route.
use super::*;
use journal::chats::{Routes, BASE};

fn task_of(action: &ChatAction) -> Option<u32> {
    match action {
        ChatAction::AnswerTask(a) => Some(a.task),
        ChatAction::CommentTask(a) => Some(a.task),
        ChatAction::InstructTask(a) => Some(a.task),
        ChatAction::ContinueWorker { task, .. } | ChatAction::AssignWake { task, .. } => {
            Some(*task)
        }
        ChatAction::WaitTask(a) => Some(a.task),
        ChatAction::CancelWait(a) => Some(a.task),
        _ => None,
    }
}

impl Writer {
    pub(super) fn address(&self) -> &str {
        self.address.as_deref().unwrap_or(BASE)
    }

    pub(super) fn in_room(
        &mut self,
        chat: String,
        host: &dyn Host,
        c: Context,
        action: ChatAction,
    ) -> Result<(ChatReply, bool), String> {
        let previous = self.address.replace(chat);
        let result = self.apply(host, c, action);
        self.address = previous;
        result
    }

    pub(super) fn for_task(
        &mut self,
        task: u32,
        host: &dyn Host,
        c: Context,
        action: ChatAction,
    ) -> Result<(ChatReply, bool), String> {
        let chat = self.journal.routes()?.task(task).to_owned();
        self.in_room(chat, host, c, action)
    }

    pub(super) fn route(
        &mut self,
        id: Option<String>,
        host: &dyn Host,
        c: Context,
        action: ChatAction,
    ) -> Result<(ChatReply, bool), String> {
        let routes = self.journal.routes()?;
        let task = task_of(&action);
        let chat = match (id, task) {
            (Some(id), None) if id == "latest" && matches!(action, ChatAction::Snapshot {}) => {
                routes.latest().to_owned()
            }
            (Some(id), Some(task)) if id != routes.task(task) => return Err(STALE.into()),
            (Some(id), _) => id,
            (None, Some(task)) => routes.task(task).to_owned(),
            (None, None) => BASE.to_owned(),
        };
        let read = matches!(
            action,
            ChatAction::LocateTurn { .. }
                | ChatAction::LocateMessage { .. }
                | ChatAction::Page { .. }
                | ChatAction::ReadImage { .. }
                | ChatAction::Search { .. }
                | ChatAction::Snapshot {}
                | ChatAction::Updates { .. }
                | ChatAction::Archive {}
        );
        if !routes.active(&chat) && (!read || !routes.exists(&chat)) {
            return Err(STALE.into());
        }
        match &action {
            ChatAction::ReadImage { turn, .. }
            | ChatAction::ContinueReply { turn, .. }
            | ChatAction::Stop { turn, .. }
                if routes.turn(turn) != chat =>
            {
                return Err(STALE.into())
            }
            ChatAction::SendMessage { request, .. } => {
                if let Some(turn) = request.strip_prefix(next_step::PREFIX) {
                    if routes.turn(turn) != chat {
                        return Err(STALE.into());
                    }
                }
                if let Some(turn) = self.journal.request_turn(request)? {
                    if routes.turn(&turn) != chat {
                        return Err("request_conflict".into());
                    }
                }
            }
            _ => (),
        }
        drop(routes);
        self.in_room(chat, host, c, action)
    }

    pub(super) fn route_notice(&mut self, source: String, summary: String) -> Result<(), String> {
        let notice = ChatRecord {
            version: 1,
            seq: 0,
            revision: 0,
            timestamp_ms: 0,
            turn: None,
            request: None,
            source,
            engine: self.selection.engine,
            model: None,
            item: ChatItem::Worker {
                run: String::new(),
                task: None,
                summary,
            },
        };
        self.journal
            .append(notice, Durability::Sync)
            .inspect_err(|_| {
                self.blocked = true;
            })?;
        self.refresh()?;
        Ok(())
    }

    pub(super) fn edit_chats(&mut self, action: &ChatAction) -> Result<(ChatReply, bool), String> {
        if self.blocked {
            return Err(BLOCKED.into());
        }
        let (source, text, chat_id) = self.journal.routes()?.edit(self.address(), action)?;
        self.route_notice(source, text)?;
        self.windows = Default::default();
        self.selection.invalidate_checkpoint();
        Ok((ChatReply::Located { chat_id }, true))
    }

    pub(super) fn locate(
        &self,
        seq: u64,
        message: Option<&str>,
    ) -> Result<(ChatReply, bool), String> {
        let record = self.journal.read(seq)?.ok_or(STALE)?;
        let turn = record.turn.as_deref().ok_or(STALE)?;
        let valid = match message {
            None => matches!(record.item, ChatItem::Turn { .. }),
            Some(expected) => {
                turn == expected
                    && matches!(
                        record.item,
                        ChatItem::User { .. } | ChatItem::Assistant { .. }
                    )
            }
        };
        if !valid {
            return Err(STALE.into());
        }
        let chat_id = self.journal.routes()?.turn(turn).to_owned();
        Ok((ChatReply::Located { chat_id }, false))
    }

    pub(super) fn project(&self, reply: &mut ChatReply) -> Result<(), String> {
        let ChatReply::Snapshot {
            snapshot, access, ..
        } = reply
        else {
            return Err(BLOCKED.into());
        };
        let routes = self.journal.routes()?;
        let id = self.address();
        let queued: Vec<_> = self.queue.iter().map(|j| j.key.turn.clone()).collect();
        let chats = routes.list(id, snapshot.active_turn.as_deref(), &queued)?;
        if routes.many() {
            snapshot.page = self.journal.page_in(None, id)?;
            if !snapshot
                .active_turn
                .as_ref()
                .is_some_and(|turn| routes.turn(turn) == id)
            {
                snapshot.active_turn = None;
                snapshot.change.activity = None;
                snapshot.change.activity_at = None;
                snapshot.change.context = None;
                snapshot.state = chats
                    .items
                    .iter()
                    .find(|i| i.id == id)
                    .and_then(|i| i.state);
            }
            if !routes.active(id) {
                snapshot.read_only = true;
                snapshot.can_assign = false;
                snapshot.can_stop = false;
                if let Some(a) = access {
                    a.ready = false;
                    a.rights.send = false;
                    a.rights.stop = false;
                }
            }
        }
        snapshot.chats = Some(chats);
        Ok(())
    }

    // A restarted answer has no UI scope. Its reserved key was made by Pending.
    pub(super) fn turn_id(&self, request: &str, random: u128) -> Result<String, String> {
        let routes = self.journal.routes()?;
        let id = if wake::bound(request) {
            let task = request
                .split('/')
                .nth(1)
                .and_then(|n| n.parse().ok())
                .ok_or(STALE)?;
            routes.task(task)
        } else {
            self.address()
        };
        if !routes.active(id) {
            return Err(STALE.into());
        }
        if id == BASE {
            return Ok(format!("{random:032x}"));
        }
        Ok(format!("{id}.{random:032x}"))
    }

    // Preserve FIFO within a conversation while giving an independent backlog
    // a turn at the Space's single execution slot. Continue always goes first.
    pub(super) fn next_job(&mut self) -> Result<Option<Job>, String> {
        let Some(first) = self.queue.front() else {
            return Ok(None);
        };
        if first.continuing || self.queue.len() == 1 {
            return Ok(self.queue.pop_front());
        }
        let routes = self.journal.routes()?;
        let next = self
            .queue
            .iter()
            .position(|job| routes.turn(&job.key.turn) != self.context_chat)
            .unwrap_or(0);
        Ok(self.queue.remove(next))
    }

    pub(super) fn task_notice(&mut self, task: u32, summary: String) -> Result<(), String> {
        self.append(
            None,
            ChatItem::Worker {
                run: String::new(),
                task: Some(task.to_string()),
                summary,
            },
            Durability::Sync,
        )
    }

    pub(super) fn task_work(routes: &Routes, chat: &str, work: &mut context::Work) {
        if routes.many() {
            work.follow.retain(|t| {
                t["task"]
                    .as_u64()
                    .is_some_and(|id| routes.task(id as u32) == chat)
            });
            work.tasks.retain(|t| {
                t["id"]
                    .as_u64()
                    .is_some_and(|id| routes.task(id as u32) == chat)
            });
            if let Some(rows) = work.workers.as_array_mut() {
                rows.retain(|worker| {
                    worker["runId"]
                        .as_str()
                        .is_some_and(|run| work.tasks.iter().any(|t| t["attempt"]["runId"] == run))
                });
            }
        }
    }
}
