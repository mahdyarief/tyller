use super::*;
use std::{
    io::{self, BufRead, BufReader, Read},
    time::{SystemTime, UNIX_EPOCH},
};
use TurnState::*;

impl Index {
    pub(super) fn valid(&self, r: &ChatRecord) -> bool {
        if let ChatItem::MemoryUpdated {
            document,
            fact,
            undo,
            author,
            ..
        } = &r.item
        {
            return r.request.is_none()
                && r.source
                    == if *author == Some(MemoryAuthor::You) {
                        "you"
                    } else {
                        "bot"
                    }
                && document.len() <= 40
                && fact.len() <= 512
                && undo.len() <= 32
                && r.turn
                    .as_ref()
                    .is_none_or(|t| self.active.as_ref() == Some(t));
        }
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
        if let ChatItem::EngineChanged { generation, .. } = r.item {
            return self.active.is_none()
                && self.queued.is_empty()
                && self.generation.checked_add(1) == Some(generation);
        }
        let Some(t) = r.turn.as_ref() else {
            return matches!(&r.item, ChatItem::Worker {run,task,summary}
                if r.request.is_none() && run.len() <= 256 && task.as_ref().is_none_or(|t|t.len()<=32)
                    && !summary.is_empty() && summary.len() <= TOOL_BYTES);
        };
        let Some(state) = self.states.get(t) else {
            return false;
        };
        match &r.item {
            ChatItem::Turn {
                state: next,
                reason,
            } => {
                (state.allows(*next)
                    || (*next == Running
                        && r.source == "bot"
                        && self.restart.permits(*state, reason.as_deref(), t)))
                    && (*next != Running || self.active.as_ref().is_none_or(|a| a == t))
            }
            ChatItem::EffectEnded { operation, .. } => self
                .effects
                .get(t)
                .is_some_and(|ops| ops.contains(operation)),
            ChatItem::MindMap { title, file } => {
                r.source == "tool"
                    && *state == Running
                    && self.active.as_ref() == Some(t)
                    && self.mapped_turn.as_ref() != Some(t)
                    && !title.is_empty()
                    && title.len() <= 480
                    && file.ends_with(".mm.md")
                    && file.len() <= 255
                    && !file.contains(['/', '\\'])
                    && !file.starts_with('.')
            }
            ChatItem::Tool { summary, .. } | ChatItem::Worker { summary, .. } => {
                summary.len() <= TOOL_BYTES && self.active.as_ref() == Some(t)
            }
            ChatItem::Assistant { .. } | ChatItem::EffectStarted { .. } => {
                self.active.as_ref() == Some(t)
            }
            _ => false,
        }
    }

    fn apply(&mut self, r: &ChatRecord, pos: Position) {
        self.revision = r.revision;
        self.index_tool(r);
        self.restart.track(r);
        match r.item {
            ChatItem::Choice {
                ref effort,
                pending,
                activation,
            } => {
                self.choices.revision = r.seq;
                if pending {
                    self.choices.pending = Some((
                        activation,
                        ChatChoice {
                            effort: effort.clone(),
                            agent_id: r.engine,
                            model_id: r.model.clone(),
                        },
                    ));
                } else {
                    self.choices.effort = effort.clone();
                    self.generation += 1;
                    self.choices.pending = None;
                    self.choices.remembered.insert(r.engine, r.model.clone());
                }
            }
            ChatItem::EngineChanged { .. } | ChatItem::User { .. } => {
                self.engine = Some(r.engine);
                if let ChatItem::EngineChanged { ref effort, .. } = r.item {
                    self.choices.effort = effort.clone();
                    self.choices.floor = r.seq;
                    self.choices.revision = r.seq;
                    self.choices.pending = None;
                } else if self
                    .choices
                    .pending
                    .as_ref()
                    .is_some_and(|(_, p)| p.agent_id == r.engine && p.model_id == r.model)
                {
                    self.choices.effort = self.choices.pending.take().and_then(|(_, p)| p.effort);
                }
                self.choices.remembered.insert(r.engine, r.model.clone());
            }
            _ => (),
        }
        self.positions.insert(r.seq, pos);
        let Some(turn) = &r.turn else {
            if let ChatItem::EngineChanged { generation, .. } = r.item {
                self.generation = generation;
            }
            return;
        };
        match &r.item {
            ChatItem::MindMap { .. } => self.mapped_turn = Some(turn.clone()),
            ChatItem::Assistant {
                batch: Some(batch), ..
            } => {
                self.latest_answer.insert(turn.clone(), *batch);
            }
            ChatItem::User {
                fingerprint,
                images,
                ..
            } => {
                for id in images {
                    self.images.insert(id.clone(), turn.clone());
                }
                self.requests
                    .entry(r.request.clone().unwrap())
                    .or_insert_with(|| (fingerprint.clone(), turn.clone(), r.seq));
            }
            ChatItem::Turn { state, reason } => {
                if reason.as_deref() == Some(super::super::effort::RESET) {
                    self.choices.effort = None;
                    self.choices.revision = r.seq;
                }
                self.states.insert(turn.clone(), *state);
                self.latest = Some(*state);
                if *state == Queued {
                    self.queued.push(turn.clone())
                } else {
                    self.queued.retain(|t| t != turn)
                }
                if matches!(state, Running | AwaitingApproval) {
                    self.active = Some(turn.clone())
                } else if self.active.as_ref() == Some(turn) {
                    self.active = None
                }
            }
            ChatItem::EffectStarted { operation } => self
                .effects
                .entry(turn.clone())
                .or_default()
                .push(operation.clone()),
            ChatItem::EffectEnded { operation, .. } => {
                let ops = self.effects.get_mut(turn).unwrap();
                ops.remove(ops.iter().position(|op| op == operation).unwrap());
                if ops.is_empty() {
                    self.effects.remove(turn);
                }
            }
            ChatItem::EngineChanged { generation, .. } => self.generation = *generation,
            _ => {}
        }
    }
}

type Entry = (ChatRecord, Position);

fn committed(index: &Index, pending: &[Entry], queued: &ChatRecord) -> bool {
    let first = &pending[0].0;
    let (Some(request), Some(turn)) = (&first.request, &first.turn) else {
        return false;
    };
    if index.requests.contains_key(request)
        || index.states.contains_key(turn)
        || queued.request != first.request
        || queued.turn != first.turn
        || queued.engine != first.engine
        || queued.model != first.model
        || !matches!(queued.item, ChatItem::Turn { state: Queued, .. })
    {
        return false;
    }
    let ChatItem::User { images, .. } = &first.item else {
        return false;
    };
    if images.iter().any(|id| index.images.contains_key(id)) {
        return false;
    }
    let mut text = String::new();
    for (r, _) in pending {
        if r.seq != first.seq && matches!(&r.item,ChatItem::User{images,..} if !images.is_empty()) {
            return false;
        }
        let ChatItem::User { text: chunk, .. } = &r.item else {
            return false;
        };
        if r.turn != first.turn
            || r.request != first.request
            || r.engine != first.engine
            || r.model != first.model
        {
            return false;
        }
        text.push_str(chunk);
    }
    let Ok(digest) = media::digest(index.generation, &text, images) else {
        return false;
    };
    text.len() <= INPUT_BYTES
        && pending
            .iter()
            .all(|(r, _)| matches!(&r.item,ChatItem::User{fingerprint,..} if fingerprint==&digest))
}

impl Writer {
    pub fn restore(&mut self) -> io::Result<()> {
        self.index.generation = 1;
        for segment in 0..=self.disk.segment {
            if !self.scan(segment)? {
                self.read_only = true;
                return Ok(());
            }
        }
        if self.disk.checkpoint(&self.index).is_err() {
            self.read_only = true;
        }
        if let Some(t) = self.index.active.clone() {
            let r = ChatRecord {
                version: 1,
                seq: 0,
                revision: 0,
                timestamp_ms: 0,
                turn: Some(t),
                request: None,
                source: if self.index.restart.stopping {
                    "host"
                } else {
                    "restart"
                }
                .into(),
                engine: self.index.engine.unwrap_or(registry::DEFAULT),
                model: None,
                item: ChatItem::Turn {
                    state: Uncertain,
                    reason: Some(
                        if self.index.restart.stopping {
                            "manual"
                        } else {
                            "interrupted"
                        }
                        .into(),
                    ),
                },
            };
            if self.write(vec![r]).is_err() {
                self.read_only = true;
            }
        }
        Ok(())
    }

    fn scan(&mut self, segment: u64) -> io::Result<bool> {
        let path = self.disk.path(segment);
        let last = segment == self.disk.segment;
        if !path.try_exists()? {
            return Ok(segment == 0 && last);
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(last)
            .open(path)?;
        if file.metadata()?.len() > SEGMENT_BYTES as u64 {
            return Ok(false);
        }
        let mut reader = BufReader::new(file);
        let mut offset = 0;
        let mut pending: Vec<Entry> = Vec::new();
        let mut seq = self.index.revision;
        let mut line = Vec::new();
        loop {
            line.clear();
            let len = reader
                .by_ref()
                .take(RECORD_BYTES as u64 + 1)
                .read_until(b'\n', &mut line)?;
            if len > RECORD_BYTES {
                return Ok(false);
            }
            if !line.ends_with(b"\n") {
                if !last && (len != 0 || !pending.is_empty() || offset == 0) {
                    return Ok(false);
                }
                // User fragments become committed only with their queued record.
                if let Some((_, p)) = pending.first() {
                    offset = p.offset
                }
                if len != 0 || !pending.is_empty() {
                    reader.get_ref().set_len(offset)?;
                    reader.get_ref().sync_all()?;
                }
                self.disk.offset = offset;
                self.disk.bytes += offset;
                return Ok(true);
            }
            let Ok((first, r)) = disk::decode(&line) else {
                return Ok(false);
            };
            if seq.checked_add(1) != Some(first) || r.revision != r.seq {
                return Ok(false);
            }
            seq = r.seq;
            let pos = Position {
                segment,
                offset,
                len,
            };
            offset += len as u64;
            if matches!(r.item, ChatItem::User { .. }) {
                pending.push((r, pos));
                continue;
            }
            if !pending.is_empty() {
                if !committed(&self.index, &pending, &r) {
                    return Ok(false);
                }
                for (part, p) in pending.drain(..) {
                    self.index.apply(&part, p)
                }
            } else if !self.index.valid(&r) {
                return Ok(false);
            }
            self.index.apply(&r, pos);
        }
    }

    pub fn write(&mut self, records: Vec<ChatRecord>) -> Result<u64, String> {
        if self.read_only {
            return Err("journal_read_only".into());
        }
        let first = self.index.revision.checked_add(1).ok_or(ERROR)?;
        let mut seq = first;
        let mut batch = Vec::new();
        let mut size = 0;
        let accepting = matches!(records[0].item, ChatItem::User { .. });
        for mut r in records {
            // The engine envelope is not an action. Only an unmatched tool
            // claim makes retry unsafe, including after a host restart.
            if let (Some(turn), ChatItem::Turn { state, reason }) = (&r.turn, &mut r.item) {
                let envelope = format!("{}_turn", r.engine.id());
                if matches!(state, Failed | Cancelled | Uncertain)
                    && self
                        .index
                        .effects
                        .get(turn)
                        .is_some_and(|ops| ops.iter().any(|op| op != &envelope))
                    && !matches!(reason.as_deref(), Some("engine_exit" | "restart"))
                {
                    *reason = Some("effect_uncertain".into());
                }
            }
            r.version = 1;
            r.timestamp_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| ERROR)?
                .as_millis() as u64;
            for mut part in split(r)? {
                part.seq = seq;
                part.revision = seq;
                seq = seq.checked_add(1).ok_or(ERROR)?;
                let line = disk::encode(&part).map_err(|_| ERROR)?;
                if line.len() > RECORD_BYTES {
                    return Err("record_too_large".into());
                }
                size += line.len();
                batch.push((part, line));
            }
        }
        if self.flush(batch, size, accepting).is_err() {
            self.read_only = true;
            return Err(ERROR.into());
        }
        Ok(first)
    }

    fn flush(
        &mut self,
        batch: Vec<(ChatRecord, Vec<u8>)>,
        size: usize,
        accepting: bool,
    ) -> io::Result<()> {
        if self.disk.offset as usize + size > SEGMENT_BYTES && self.disk.offset > 0 {
            self.disk.rotate(&mut self.index)?
        }
        let mut data = Vec::new();
        let mut entries = Vec::new();
        for (part, line) in batch {
            if data.len() + line.len() > SEGMENT_BYTES {
                self.persist(&mut entries, &data)?;
                self.disk.rotate(&mut self.index)?;
                data.clear();
            }
            let pos = Position {
                segment: self.disk.segment,
                offset: self.disk.offset + data.len() as u64,
                len: line.len(),
            };
            entries.push((part, pos));
            data.extend(line);
        }
        self.persist(&mut entries, &data)?;
        if accepting && self.index.requests.len().is_multiple_of(INDEX_TURNS) {
            self.disk.checkpoint(&self.index)?
        }
        Ok(())
    }

    fn persist(&mut self, entries: &mut Vec<Entry>, data: &[u8]) -> io::Result<()> {
        self.disk.append(data)?;
        for (r, p) in entries.drain(..) {
            self.index.apply(&r, p)
        }
        Ok(())
    }
}

fn split(mut r: ChatRecord) -> Result<Vec<ChatRecord>, String> {
    let text = match &mut r.item {
        ChatItem::User { text, .. } | ChatItem::Assistant { text, .. } => std::mem::take(text),
        _ => return Ok(vec![r]),
    };
    r.seq = u64::MAX;
    r.revision = u64::MAX;
    let overhead = disk::encode(&r).map_err(|_| ERROR)?.len();
    if overhead + 6 > RECORD_BYTES {
        return Err("record_too_large".into());
    }
    let mut parts = Vec::new();
    let mut start = 0;
    let mut used = overhead;
    for (at, ch) in text.char_indices() {
        let cost = match ch {
            '"' | '\\' | '\n' | '\r' | '\t' | '\x08' | '\x0c' => 2,
            '\0'..='\x1f' => 6,
            _ => ch.len_utf8(),
        };
        if used + cost > RECORD_BYTES {
            parts.push(chunk(r.clone(), &text[start..at]));
            if let ChatItem::User { images, .. } = &mut r.item {
                images.clear();
            }
            start = at;
            used = overhead;
        }
        used += cost;
    }
    parts.push(chunk(r, &text[start..]));
    Ok(parts)
}
fn chunk(mut r: ChatRecord, s: &str) -> ChatRecord {
    match &mut r.item {
        ChatItem::User { text, .. } | ChatItem::Assistant { text, .. } => s.clone_into(text),
        _ => unreachable!(),
    }
    r
}
