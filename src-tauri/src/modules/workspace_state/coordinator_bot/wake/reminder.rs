//! One promise per task to look at it again. It starts no turn and costs
//! nothing: the owner gets one notice at the due time, also when that passed
//! while Tyller was closed.
use super::check_back::{Check, Checks};
use super::*;
use serde_json::Value;

/// Short waits keep the time right across suspend and clock changes.
const STEP: u64 = 300;
const EXPIRES: u64 = 7 * 86400;
const AHEAD: u64 = 90 * 86400;
const REASON_CHARS: usize = 140;
const MAX: usize = 50;

#[derive(Clone, Serialize, Deserialize)]
struct Reminder {
    /// The task as it was then.
    revision: u64,
    reason: String,
    due: u64,
    expires: u64,
    /// Who asked for it. None is a promise of the Coordinator.
    by: Option<Principal>,
    /// When the owner was told.
    told: Option<u64>,
    /// An older version kept the checks of waits here too.
    #[serde(default, skip_serializing)]
    check: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(in super::super) struct Reminders {
    #[serde(default)]
    tasks: std::collections::BTreeMap<u32, Reminder>,
    /// When a wait is looked at again. No reminder moves or ends one.
    #[serde(default)]
    pub(super) checks: Checks,
    /// Tool receipts up to here have been read.
    #[serde(default)]
    checked: u64,
}

impl Reminders {
    /// Takes over the checks of an older version with their times.
    pub(super) fn split(&mut self) {
        let old = self.tasks.iter().filter(|(_, r)| r.check);
        let old = old.map(|(&id, r)| {
            let check = Check {
                revision: r.revision,
                due: r.due,
                reason: String::new(),
                named: false,
                quiet: r.told.is_some() && r.reason.is_empty(),
                told: r.told,
                seen: false,
            };
            (id, check)
        });
        self.checks.extend(old.collect::<Vec<_>>());
        self.tasks.retain(|_, r| !r.check);
    }

    pub(super) fn due(&self) -> Option<u64> {
        let open = self.tasks.values().filter(|r| r.told.is_none());
        let checks = self.checks.values().filter(|c| c.told.is_none());
        open.map(|r| r.due).chain(checks.map(|c| c.due)).min()
    }

    pub(super) fn status(&self) -> Vec<ReminderStatus> {
        let reminders = self.tasks.iter().map(|(&task, r)| ReminderStatus {
            task,
            revision: r.revision,
            reason: r.reason.clone(),
            due: r.due,
            told: r.told,
            by_owner: r.by.is_some(),
            check_back: false,
            by_coordinator: false,
        });
        let checks = self.checks.iter().filter(|(_, c)| !c.seen);
        let checks = checks.map(|(&task, c)| ReminderStatus {
            task,
            revision: c.revision,
            reason: c.reason.clone(),
            due: c.due,
            told: c.told,
            by_owner: false,
            check_back: true,
            by_coordinator: c.quiet,
        });
        reminders.chain(checks).collect()
    }

    /// When the Coordinator said it looks at the task again. A reminder of the
    /// owner is no such promise.
    pub(super) fn promised(&self, task: u32) -> Option<u64> {
        let own = self.tasks.get(&task);
        let own = own.filter(|r| r.by.is_none() && r.told.is_none());
        own.map(|r| r.due)
    }

    /// One reminder per task: a new one takes the place of the old one.
    fn set(&mut self, task: u32, reminder: Reminder) -> Result<String, String> {
        if !self.tasks.contains_key(&task) && self.tasks.len() >= MAX {
            return Err("too_many_reminders".into());
        }
        let line = format!("Reminder set · Task #{task} · {}", reminder.reason);
        self.tasks.insert(task, reminder);
        Ok(line)
    }

    fn end(&mut self, task: u32) -> Option<String> {
        let old = self.tasks.remove(&task)?;
        let open = old.told.is_none();
        open.then(|| format!("Reminder cancelled · Task #{task}"))
    }

    /// The owner did what a told hint asked for, or put it away.
    pub(super) fn looked(&mut self, task: u32) -> bool {
        let hint = self.checks.get_mut(&task);
        let Some(hint) = hint.filter(|c| c.told.is_some() && !c.quiet && !c.seen) else {
            return false;
        };
        hint.seen = true;
        true
    }

    /// The reminders the owner has been told about, for the bell.
    pub(in super::super) fn told(&self) -> Vec<Told> {
        let told = |(&task, r): (&u32, &Reminder)| {
            Some(Told {
                task,
                revision: r.revision,
                reason: r.reason.clone(),
                at: r.told?,
            })
        };
        let hint = |(&task, c): (&u32, &Check)| {
            Some(Told {
                task,
                revision: c.revision,
                reason: c.reason.clone(),
                at: c.told.filter(|_| !c.quiet && !c.seen)?,
            })
        };
        let hints = self.checks.iter().filter_map(hint);
        self.tasks.iter().filter_map(told).chain(hints).collect()
    }

    /// Arms or ends what the Coordinator said in a successful `task_update`.
    /// Returns the line for the chat.
    fn hear(&mut self, record: &ChatRecord) -> Option<(u32, String)> {
        // However it was closed, also by the owner.
        if let ChatItem::Closed(closure) = &record.item {
            return self.end(closure.task).map(|line| (closure.task, line));
        }
        let ChatItem::EffectEnded {
            operation,
            receipt: Some(receipt),
            success: true,
        } = &record.item
        else {
            return None;
        };
        if record.source != "tool" || !operation.starts_with("task_update") {
            return None;
        }
        let receipt: Value = serde_json::from_str(receipt).ok()?;
        let task = u32::try_from(receipt["task"].as_u64()?).ok()?;
        let closed = matches!(receipt["status"].as_str(), Some("done" | "canceled"));
        match receipt["remindAt"].as_u64() {
            Some(0) => {
                self.checks.remove(&task);
                self.end(task)
            }
            None if closed => self.end(task),
            None => None,
            Some(due) if receipt["status"] == "waiting" => {
                // The due check of a wait. The owner's own reminder stays.
                self.tasks.retain(|id, r| *id != task || r.by.is_some());
                let reason: String = receipt["remindWhy"].as_str().unwrap_or_default().into();
                let line = format!("Next check set · Task #{task} · {reason}");
                let check = Check {
                    revision: receipt["revision"].as_u64().unwrap_or_default(),
                    due,
                    reason,
                    named: true,
                    quiet: true,
                    told: None,
                    seen: false,
                };
                self.checks.insert(task, check);
                Some(line)
            }
            Some(due) => {
                let reminder = Reminder {
                    revision: receipt["revision"].as_u64().unwrap_or_default(),
                    reason: receipt["remindWhy"].as_str().unwrap_or_default().into(),
                    due,
                    expires: due + EXPIRES,
                    by: None,
                    told: None,
                    check: false,
                };
                self.set(task, reminder).ok()
            }
        }
        .map(|line| (task, line))
    }
}

/// Sleeps until `due` and then tells it. A failed look is tried again.
pub(super) fn timer(id: String, due: u64) -> tauri::async_runtime::JoinHandle<()> {
    tauri::async_runtime::spawn(async move {
        loop {
            let time = now();
            if time < due {
                tokio::time::sleep(Duration::from_secs((due - time).min(STEP))).await;
                continue;
            }
            let id = id.clone();
            let told = tauri::async_runtime::spawn_blocking(move || scheduler::tell(&id)).await;
            if matches!(told, Ok(Ok(()))) {
                return;
            }
            log::warn!("A reminder could not be told yet");
            tokio::time::sleep(Duration::from_secs(STEP)).await;
        }
    })
}

impl Writer {
    /// Takes over promises from the tool receipts since the last pass.
    pub(super) fn hear_promises(&mut self) -> Result<bool, String> {
        let records = self.since(self.wake.reminders.checked)?;
        let Some(last) = records.last().map(|r| r.seq) else {
            return Ok(false);
        };
        let mut next = self.wake.clone();
        let mut lines = vec![];
        for record in &records {
            lines.extend(next.reminders.hear(record));
        }
        next.reminders.checked = last;
        if lines.is_empty() {
            self.wake = next;
            return Ok(false);
        }
        next.save(self)?;
        self.wake = next;
        for (task, line) in lines {
            self.task_notice(task, line)?;
        }
        Ok(true)
    }

    /// Tells every reminder that is due, once. Saved first: a crash in between
    /// costs the line in the chat, never a second notice.
    pub(super) fn remind(&mut self, host: &dyn Host, at: u64) -> Result<bool, String> {
        if self.wake.reminders.due().is_none_or(|due| due > at) {
            return Ok(false);
        }
        let desktop = Principal::Desktop(scheduler::window(&self.space)).context(self);
        let work = host.work(&desktop)?;
        let open = host.open_work(&desktop).unwrap_or_default();
        let mut next = self.wake.clone();
        next.check_back(&work.tasks, &open, at);
        let mut lines = next.tell_checks(&work.tasks, &open, at);
        next.reminders.tasks.retain(|&id, r| {
            if r.told.is_some() || r.due > at {
                return true;
            }
            // A closed task owes nothing any more.
            let Some(row) = work.tasks.iter().find(|t| t["id"] == id) else {
                return false;
            };
            if at > r.expires {
                lines.push((
                    id,
                    format!("Reminder for task #{id} expired · {}", r.reason),
                ));
                return false;
            }
            r.told = Some(at);
            r.revision = row["revision"].as_u64().unwrap_or(r.revision);
            lines.push((id, format!("Reminder · Task #{id} · {}", r.reason)));
            true
        });
        next.save(self)?;
        self.wake = next;
        for (task, line) in lines {
            self.task_notice(task, line)?;
        }
        Ok(true)
    }

    pub(super) fn set_reminder(
        &mut self,
        host: &dyn Host,
        c: &Context,
        ask: Reminding,
        at: u64,
    ) -> Result<(), String> {
        let action = ChatAction::Remind(ask.clone());
        if self.change.activation_epoch != c.activation || !host.current(c, &action) {
            return Err(STALE.into());
        }
        if self.blocked {
            return Err(BLOCKED.into());
        }
        let mut next = self.wake.clone();
        let line = if ask.due == 0 {
            // One that was told already ends without a line.
            let own = next.reminders.tasks.contains_key(&ask.task);
            if !own && !next.reminders.looked(ask.task) {
                return Err(STALE.into());
            }
            next.reminders.end(ask.task)
        } else {
            let reason = ask.reason.trim();
            if ask.due <= at
                || ask.due > at + AHEAD
                || reason.is_empty()
                || reason.chars().count() > REASON_CHARS
                || reason.chars().any(char::is_control)
            {
                return Err("invalid_request".into());
            }
            let work = host.work(c)?;
            let same = |t: &&Value| t["id"] == ask.task && t["revision"] == ask.revision;
            work.tasks.iter().find(same).ok_or(STALE)?;
            let reminder = Reminder {
                revision: ask.revision,
                reason: reason.into(),
                due: ask.due,
                expires: ask.due + EXPIRES,
                by: Some(Principal::from(c)),
                told: None,
                check: false,
            };
            Some(next.reminders.set(ask.task, reminder)?)
        };
        next.save(self)?;
        self.wake = next;
        line.map_or(Ok(()), |line| self.task_notice(ask.task, line))
    }
}
