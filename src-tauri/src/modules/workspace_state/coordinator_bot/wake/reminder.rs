//! One promise per task to look at it again. It starts no turn and costs
//! nothing: the owner gets one notice at the due time, also when that passed
//! while Tyller was closed.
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
    /// Set by `check_back`.
    #[serde(default)]
    check: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(in super::super) struct Reminders {
    #[serde(default)]
    tasks: std::collections::BTreeMap<u32, Reminder>,
    /// Tool receipts up to here have been read.
    #[serde(default)]
    checked: u64,
}

impl Reminders {
    pub(super) fn due(&self) -> Option<u64> {
        let open = self.tasks.values().filter(|r| r.told.is_none());
        open.map(|r| r.due).min()
    }

    pub(super) fn status(&self) -> Vec<ReminderStatus> {
        self.tasks
            .iter()
            .map(|(&task, r)| ReminderStatus {
                task,
                revision: r.revision,
                reason: r.reason.clone(),
                due: r.due,
                told: r.told,
                by_owner: r.by.is_some(),
                check_back: r.check,
            })
            .collect()
    }

    /// One reminder per task: a new one takes the place of the old one.
    fn set(&mut self, task: u32, reminder: Reminder) -> Result<String, String> {
        let asked = self.tasks.values().filter(|r| !r.check).count();
        if !self.asked(task) && asked >= MAX {
            return Err("too_many_reminders".into());
        }
        let line = format!("Reminder set · Task #{task} · {}", reminder.reason);
        self.tasks.insert(task, reminder);
        Ok(line)
    }

    fn end(&mut self, task: u32) -> Option<String> {
        let old = self.tasks.remove(&task)?;
        // Nobody asked for a hint, so nobody misses it.
        let open = old.told.is_none() && !old.check;
        open.then(|| format!("Reminder cancelled · Task #{task}"))
    }

    /// Whether somebody asked for a reminder of this task.
    pub(super) fn asked(&self, task: u32) -> bool {
        self.tasks.get(&task).is_some_and(|r| !r.check)
    }

    pub(super) fn check_back(&mut self, task: u32, revision: u64, due: u64) {
        let reminder = Reminder {
            revision,
            reason: String::new(),
            due,
            // However long Tyller was closed, the task still waits.
            expires: u64::MAX,
            by: None,
            told: None,
            check: true,
        };
        self.tasks.insert(task, reminder);
    }

    /// What a hint will say, from what is known by then.
    pub(super) fn explain(&mut self, task: u32, reason: String) {
        let hint = self.tasks.get_mut(&task);
        if let Some(hint) = hint.filter(|r| r.check && r.told.is_none()) {
            hint.reason = reason;
        }
    }

    /// The owner did what a told hint asked for.
    pub(super) fn looked(&mut self, task: u32) {
        self.tasks
            .retain(|&id, r| id != task || !r.check || r.told.is_none());
    }

    pub(super) fn drop_check(&mut self, task: u32) {
        self.tasks.retain(|&id, r| id != task || !r.check);
    }

    /// Ends a reminder that was only about this.
    pub(super) fn finish(&mut self, task: u32, reason: &str) {
        self.tasks.retain(|&id, r| id != task || r.reason != reason);
    }

    /// The reminders the owner has been told about, for the bell.
    pub(in super::super) fn told(&self) -> Vec<Told> {
        let told = |(&task, r): (&u32, &Reminder)| {
            Some(Told {
                task,
                revision: r.revision,
                reason: r.reason.clone(),
                at: r.told.filter(|_| !r.reason.is_empty())?,
            })
        };
        self.tasks.iter().filter_map(told).collect()
    }

    /// Arms or ends what the Coordinator said in a successful `task_update`.
    /// Returns the line for the chat.
    fn hear(&mut self, record: &ChatRecord) -> Option<String> {
        // However it was closed, also by the owner.
        if let ChatItem::Closed(closure) = &record.item {
            return self.end(closure.task);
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
            Some(0) => self.end(task),
            None if closed => self.end(task),
            None => None,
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
        for line in lines {
            self.notice(line)?;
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
        let mut next = self.wake.clone();
        next.check_back(&work.tasks, at);
        let mut lines = vec![];
        next.reminders.tasks.retain(|&id, r| {
            if r.told.is_some() || r.due > at {
                return true;
            }
            // A closed task owes nothing any more.
            let Some(row) = work.tasks.iter().find(|t| t["id"] == id) else {
                return false;
            };
            if at > r.expires {
                lines.push(format!("Reminder for task #{id} expired · {}", r.reason));
                return false;
            }
            r.told = Some(at);
            r.revision = row["revision"].as_u64().unwrap_or(r.revision);
            if r.check && row["setBy"] == "agent" {
                // The Coordinator set this wait, so it looks again. See `next_move`.
                r.reason.clear();
                return true;
            }
            lines.push(format!("Reminder · Task #{id} · {}", r.reason));
            true
        });
        next.save(self)?;
        self.wake = next;
        for line in lines {
            self.notice(line)?;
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
            next.reminders.tasks.get(&ask.task).ok_or(STALE)?;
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
        line.map_or(Ok(()), |line| self.notice(line))
    }
}
