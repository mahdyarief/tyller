use super::*;
use std::collections::HashSet;

impl Writer {
    pub(super) fn reconcile(&mut self, host: &dyn Host, restart: bool) -> Result<(), String> {
        let Some(owner) = self.wake.owner.as_ref() else {
            return Ok(());
        };
        if self.wake.paused.is_some() || self.active.is_some() || !self.queue.is_empty() {
            return Ok(());
        }
        let c = owner.context(self);
        if !host.current(&c, &manage(true)) {
            return self.pause("Device permission revoked");
        }
        if let Some(reason) = self.wake.limit(now()) {
            return self.pause(reason);
        }
        let mut next = self.wake.clone();
        let mut reports = HashMap::new();
        let mut tracked = HashSet::new();
        let mut before = None;
        // Only turnless worker records come from the bot-owned board. Newest
        // sequence per run wins even across page and restart boundaries.
        loop {
            let page = self.journal.page(before)?;
            for r in page
                .records
                .iter()
                .rev()
                .take_while(|r| r.seq > self.wake.cursor)
            {
                next.cursor = next.cursor.max(r.seq);
                if r.source != "worker" || r.turn.is_some() {
                    continue;
                }
                if let ChatItem::Worker { run, task, .. } = &r.item {
                    let id = task.as_ref().and_then(|s| s.parse::<u64>().ok());
                    if let Some(id) = id {
                        tracked.insert(id);
                    }
                    if !run.is_empty() {
                        reports.entry(run.clone()).or_insert(id);
                    }
                }
            }
            before = page.next_before.filter(|seq| *seq > self.wake.cursor + 1);
            if before.is_none() {
                break;
            }
        }
        if reports.is_empty() && tracked.is_empty() && next.tasks.is_empty() {
            self.wake.cursor = next.cursor;
            return Ok(());
        }
        let work = host.work(&c)?;
        let mut open = HashSet::new();
        let mut changed = Vec::new();
        for row in &work.tasks {
            let id = row["id"].as_u64().ok_or(STALE)?;
            let revision = row["revision"].as_u64().ok_or(STALE)?;
            let person = row["personRevision"].as_u64().ok_or(STALE)?;
            open.insert(id);
            if tracked.contains(&id) {
                next.tasks.entry(id).or_insert_with(|| Task {
                    person,
                    ..Default::default()
                });
            }
            let Some(t) = next.tasks.get_mut(&id) else {
                continue;
            };
            let mut trigger = person > t.person;
            if let Some((expected, by)) = t.assigned.take() {
                if !host.current(
                    &by.context(self),
                    &ChatAction::AssignWake {
                        task: id as u32,
                        revision,
                        generation: self.change.generation,
                    },
                ) {
                    self.wake.tasks.remove(&id);
                    return self.pause("Device permission revoked");
                }
                trigger |= expected == revision;
            }
            t.person = t.person.max(person);
            if trigger {
                changed.push(format!("#{id}"));
            }
        }
        next.tasks.retain(|id, _| open.contains(id));
        reports.retain(|_, id| id.is_none_or(|n| open.contains(&n)));
        if reports.is_empty() && changed.is_empty() {
            if next.cursor != self.wake.cursor
                || next.tasks.len() != self.wake.tasks.len()
                || self.wake.tasks.values().any(|t| t.assigned.is_some())
            {
                next.save(self)?;
                self.wake = next;
            }
            return Ok(());
        }
        if self.terminal_selected()
            || !host.available(self.selection.engine)
            || !host.bridge_available()
            || !host.policy(&c, self.selection.engine).is_ok_and(|p| p.mcp)
        {
            return self.pause("Engine unavailable");
        }
        let prefix = if restart {
            "Missed work after restart"
        } else {
            "Automatic turn"
        };
        let text=format!("{prefix} · {} worker updates · {} task updates {}. Review current work and follow up where needed.",reports.len(),changed.len(),changed.join(", "));
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| BLOCKED)?;
        let action = ChatAction::SendMessage {
            choice_revision: None,
            generation: self.change.generation,
            request: format!("wake/{:032x}", u128::from_be_bytes(bytes)),
            text,
        };
        let (ChatReply::Accepted { turn, .. }, true) = self.apply(host, c, action)? else {
            return Err(STALE.into());
        };
        // Leave the durable cursors untouched until Running. A restart cancels
        // an unstarted receipt and reconstructs one batch from those cursors.
        next.pending = Some(turn);
        self.wake = next;
        Ok(())
    }
}
