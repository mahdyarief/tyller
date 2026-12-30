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
        let bell = id.as_deref() == Some("latest");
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
            | ChatAction::EndReply { turn, .. }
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
        if matches!(
            action,
            ChatAction::Snapshot {}
                | ChatAction::Updates { .. }
                | ChatAction::MemorySave { .. }
                | ChatAction::MemoryUndo { .. }
        ) {
            if let Some((turn, _)) = routes
                .live
                .iter()
                .rev()
                .find(|(t, _)| routes.turn(t) == chat)
            {
                self.focus(turn);
            }
        }
        drop(routes);
        let mut result = self.in_room(chat, host, c, action)?;
        if bell {
            if let ChatReply::Snapshot { snapshot, .. } = &mut result.0 {
                let chats = snapshot.chats.as_mut().ok_or(STALE)?;
                for (room, seq, input) in self.journal.routes()?.notices() {
                    let mut records = Vec::new();
                    if let Some(seq) = input {
                        records.extend(self.journal.read(seq)?);
                    }
                    records.push(self.journal.read(seq)?.ok_or(STALE)?);
                    chats.notices.push((room.to_owned(), records));
                }
            }
        }
        Ok(result)
    }

    // Ending one decision must neither launch the next queued message nor
    // change a task or a tool receipt. Cancel waiting messages separately.
    pub(super) fn end_reply(&mut self, turn: &str, seq: u64) -> Result<(), String> {
        let routes = self.journal.routes()?;
        let chat = self.address();
        if !self
            .owner_interruptions(&routes, chat)?
            .iter()
            .any(|b| b.turn == turn && b.seq == seq)
            || routes.live.iter().any(|(t, _)| routes.turn(t) == chat)
            || self.queue.iter().any(|j| routes.turn(&j.key.turn) == chat)
        {
            return Err(STALE.into());
        }
        self.route_notice(
            format!("end_reply/{turn}"),
            format!(
                "Ended reply #{seq} without retrying. Check Tasks and history for any effects."
            ),
        )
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
        self.selection.discard_archived(&*self.journal.routes()?);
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

    pub(super) fn project(
        &self,
        reply: &mut ChatReply,
        host: &dyn Host,
        c: &Context,
    ) -> Result<(), String> {
        let ChatReply::Snapshot {
            snapshot, access, ..
        } = reply
        else {
            return Err(BLOCKED.into());
        };
        let routes = self.journal.routes()?;
        let id = self.address();
        let queued: Vec<_> = self.queue.iter().map(|j| j.key.turn.clone()).collect();
        let mut chats = routes.list(id, snapshot.active_turn.as_deref(), &queued)?;
        if routes.many() {
            snapshot.page = self.journal.page_in(None, id)?;
            let room = chats.items.iter().find(|i| i.id == id).ok_or(STALE)?;
            snapshot.active_turn = room.running.first().cloned();
            snapshot.state = room.state;
            if snapshot.active_turn.is_none() {
                if let Some(access) = access {
                    let selection = &self.selection;
                    access.active.model_id = selection
                        .remembered
                        .get(&selection.engine)
                        .cloned()
                        .flatten();
                    access.active.effort = selection.next_effort.clone();
                    access.pending = selection.pending.clone();
                }
                snapshot.change.turn = None;
                snapshot.change.activity = None;
                snapshot.change.activity_at = None;
                snapshot.change.context = None;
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
        if snapshot.can_stop && !snapshot.read_only && access.as_ref().is_none_or(|a| a.rights.stop)
        {
            chats.stop_generation = Some(snapshot.change.generation);
        }
        let cuts = self.owner_interruptions(&routes, id)?;
        if let Some(cut) = cuts.first().filter(|_| chats.stop_generation.is_some()) {
            let end = ChatAction::EndReply {
                turn: cut.turn.clone(),
                seq: cut.seq,
                generation: snapshot.change.generation,
            };
            if host.current(c, &end) && host.wait_access(c, snapshot.engine, &end) {
                chats.end_generation = chats.stop_generation;
            }
        }
        chats.interruptions = Some(
            cuts.into_iter()
                .map(|cut| (cut.turn, cut.seq, cut.reason))
                .collect(),
        );
        if !snapshot.read_only && self.selection.needs_review(c, id)? {
            chats.review_required = Some(true);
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
