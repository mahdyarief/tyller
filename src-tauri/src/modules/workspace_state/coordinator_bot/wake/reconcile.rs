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
        // Keep reports visible even when the checks below pause this mode.
        let book = self.observe(host)?;
        if !host.current(&c, &manage(true)) {
            return self.pause("Device permission revoked");
        }
        if let Some(reason) = self.wake.limit(now()) {
            return self.pause(reason);
        }
        let mut next = self.wake.clone();
        // Workers append without this lock. Leave a report that `observe` has
        // not recorded to the next pass.
        let seen = if book.runs.is_empty() {
            u64::MAX
        } else {
            next.follow.cursor
        };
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
                .filter(|r| r.seq <= seen)
            {
                next.cursor = next.cursor.max(r.seq);
                if r.source != "worker" || r.turn.is_some() {
                    continue;
                }
                if let ChatItem::Worker { run, task, summary } = &r.item {
                    // The worker has this message. Its next report brings it here.
                    if summary.starts_with(follow::OWNER) {
                        continue;
                    }
                    let id = task.as_ref().and_then(|s| s.parse::<u64>().ok());
                    if let Some(id) = id {
                        tracked.insert(id);
                    }
                    if !run.is_empty() {
                        let tracked = follow::reviewable(summary)
                            && book
                                .runs
                                .get(run)
                                .is_some_and(|(t, _)| Some(u64::from(*t)) == id);
                        reports.entry(run.clone()).or_insert((id, tracked));
                    }
                }
            }
            before = page.next_before.filter(|seq| *seq > self.wake.cursor + 1);
            if before.is_none() {
                break;
            }
        }
        for (run, id) in std::mem::take(&mut next.deferred) {
            reports.entry(run).or_insert((id, false));
        }
        // A tracked report follows its review state, so a repeat cannot start a turn.
        reports.retain(|_, (id, tracked)| !*tracked && !id.is_some_and(|n| next.follow.capped(n)));
        for (id, run) in next.follow.ready() {
            reports.insert(run, (Some(id.into()), true));
        }
        let held = next.follow.hold();
        if reports.is_empty() && held.is_empty() && tracked.is_empty() && next.tasks.is_empty() {
            self.wake.cursor = next.cursor;
            return Ok(());
        }
        let work = host.work(&c)?;
        let routes = self.journal.routes()?;
        let owner_chat =
            |id: Option<u64>| id.map_or(routes.home(), |task| routes.task(task as u32));
        let open_ids: HashSet<_> = work
            .tasks
            .iter()
            .filter_map(|row| row["id"].as_u64())
            .collect();
        reports.retain(|_, (id, _)| id.is_none_or(|n| open_ids.contains(&n)));
        let mut chat = reports.values().map(|(id, _)| owner_chat(*id)).min();
        reports.retain(|run, (id, tracked)| {
            if Some(owner_chat(*id)) == chat {
                return true;
            }
            if !*tracked {
                next.deferred.insert(run.clone(), *id);
            }
            false
        });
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
            let destination = owner_chat(Some(id));
            if (t.assigned.is_some() || person > t.person)
                && *chat.get_or_insert(destination) != destination
            {
                continue;
            }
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
        reports.retain(|_, (id, _)| id.is_none_or(|n| open.contains(&n)));
        if reports.is_empty() && changed.is_empty() {
            if next.cursor != self.wake.cursor
                || next.deferred != self.wake.deferred
                || !held.is_empty()
                || next.tasks.len() != self.wake.tasks.len()
                || self.wake.tasks.values().any(|t| t.assigned.is_some())
            {
                next.save(self)?;
                self.wake = next;
            }
            return Ok(());
        }
        if !host.installed(&c, self.selection.engine)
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
        let count = |n: usize, what: &str| {
            let end = if n == 1 { "" } else { "s" };
            (n > 0).then(|| format!(" · {n} {what} update{end}"))
        };
        let mut text = prefix.to_owned();
        text.extend(count(reports.len(), "worker"));
        if let Some(tasks) = count(changed.len(), "task") {
            text.push_str(&format!("{tasks} {}", changed.join(", ")));
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| BLOCKED)?;
        let action = ChatAction::SendMessage {
            images: vec![],
            choice_revision: None,
            generation: self.change.generation,
            request: format!("wake/{:032x}", u128::from_be_bytes(bytes)),
            text,
        };
        let (ChatReply::Accepted { turn, .. }, true) =
            self.in_room(chat.unwrap_or(routes.home()).to_owned(), host, c, action)?
        else {
            return Err(STALE.into());
        };
        let input = &mut self.queue.back_mut().ok_or(STALE)?.input;
        input.push_str(delivery_policy::WOKEN);
        // Leave the durable cursors untouched until Running. A restart cancels
        // an unstarted receipt and reconstructs one batch from those cursors.
        let mut reviews: Vec<u32> = reports
            .values()
            .filter(|(_, tracked)| *tracked)
            .filter_map(|(id, _)| u32::try_from((*id)?).ok())
            .collect();
        reviews.sort_unstable();
        if !reviews.is_empty() {
            let mut words = format!(
                "\nReports waiting for a decision: tasks {reviews:?}. {}",
                context::REPORT_REVIEW
            );
            for id in &reviews {
                words.push_str(&self.owner_words(*id)?.1);
            }
            self.queue.back_mut().ok_or(STALE)?.input.push_str(&words);
        }
        next.follow.admit(&turn, reviews);
        next.pending = Some(turn);
        self.wake = next;
        Ok(())
    }
}
