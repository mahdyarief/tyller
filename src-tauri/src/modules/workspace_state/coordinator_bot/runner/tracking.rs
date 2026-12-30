//! Every accepted piece of work has a task. The tool receipts of a turn bind
//! the person's request to the task it created or reused. The host makes the
//! task of a turn that worked without one, and writes the same kind of receipt.
use super::*;

/// UI and journal ignore operations that end with `_turn` as steps.
use journal::restart::TRACK as OPERATION;

/// What a turn did, from the tool events of its engine.
#[derive(Default)]
pub(super) struct Work {
    edited: bool,
    used: bool,
}

impl Work {
    pub(super) fn tool(&mut self, tool: &str) {
        self.edited |= edits(tool);
        self.used |= !aside(tool);
    }
}

/// Tools that never are work on a request.
fn aside(tool: &str) -> bool {
    tool.starts_with("memory_")
        || matches!(
            tool,
            "task_wait"
                | "request_status"
                | "history_read"
                | "coordinator_guide"
                | "mindmap_create"
                | "task_list"
                | "agent_list"
                | "agent_status"
                | "search_tools"
                | "tool_search"
                | "Tool search"
        )
}

/// Native and bridge tools that always change files. A shell may only look.
fn edits(tool: &str) -> bool {
    matches!(
        tool,
        "Write" | "Edit" | "write_file" | "edit_file" | "file_write"
    )
}

// shortcut: English and Indonesian only, so work asked for in another language
// is marked only after a file edit. Add words when a third language is needed.
const QUESTION: &[&str] = &[
    "how",
    "what",
    "why",
    "when",
    "where",
    "who",
    "which",
    "is",
    "are",
    "does",
    "did",
    "apa",
    "apakah",
    "kenapa",
    "mengapa",
    "bagaimana",
    "gimana",
    "kapan",
    "siapa",
    "berapa",
    "mana",
    "show",
    "list",
    "tell",
    "explain",
    "describe",
    "tampilkan",
    "lihat",
    "jelaskan",
    "sebutkan",
];
const WORK: &[&str] = &[
    "fix",
    "add",
    "create",
    "implement",
    "build",
    "update",
    "change",
    "remove",
    "delete",
    "rename",
    "refactor",
    "install",
    "deploy",
    "commit",
    "push",
    "merge",
    "review",
    "test",
    "investigate",
    "perbaiki",
    "tambah",
    "tambahkan",
    "buat",
    "buatkan",
    "ubah",
    "ganti",
    "hapus",
    "kerjakan",
    "jalankan",
    "pasang",
    "selesaikan",
    "tinjau",
    "periksa",
    "lanjutkan",
    "verify",
    "check",
    "close",
    "finish",
    "continue",
    "verifikasi",
    "cek",
    "tutup",
];
const PROMISE: &[&str] = &[
    "i'll ",
    "i’ll ",
    "i will ",
    "i'm going to ",
    "saya akan ",
    "akan saya ",
    "segera saya ",
];

fn asks_for_work(request: &str) -> Option<bool> {
    let text = request.to_lowercase();
    let mut words = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty());
    let first = words.next()?;
    if QUESTION.contains(&first) {
        return Some(false);
    }
    if WORK.contains(&first) || words.any(|word| WORK.contains(&word)) {
        return Some(true);
    }
    text.trim_end().ends_with('?').then_some(false)
}

/// Words alone are only a guess, so an unnamed change needs both a request for
/// work and a tool that ran. An interrupted turn could not finish either. One
/// that `names` its task leaves no doubt what it is about, also when every call
/// was refused or none was made.
fn accepted(request: &str, reply: &str, work: &Work, interrupted: bool, names: bool) -> bool {
    work.edited
        || ((work.used || interrupted || names)
            && asks_for_work(request).unwrap_or_else(|| {
                let reply = reply.to_lowercase();
                PROMISE.iter().any(|words| reply.contains(words))
            }))
}

/// The code the chat explains. Other errors carry no detail to the page.
fn refusal(error: &str) -> &'static str {
    match error {
        "queue_full" => "queue_full",
        "not granted" => "not_granted",
        _ => "unavailable",
    }
}

pub(super) fn unconfirmed(effects: &[String]) -> bool {
    effects.iter().any(|effect| {
        matches!(
            effect.split_whitespace().next(),
            Some("agent_spawn" | "agent_assign" | "task_create")
        )
    })
}

impl Writer {
    /// Makes the task of a turn that ends now, unless it has one.
    pub(super) fn track(
        &mut self,
        host: &dyn Host,
        job: &Job,
        reply: &str,
        work: &Work,
        interrupted: bool,
    ) -> Result<(), String> {
        if !job.policy.mcp || job.automatic || job.review.is_some() {
            return Ok(());
        }
        // The journal has the person's words also when a restart replaced the input.
        let Some(record) = self.journal.read(job.seq)? else {
            return Ok(());
        };
        let turn = &job.key.turn;
        let Some(text) = self.request_text(&record, turn)? else {
            return Ok(());
        };
        let words = mentioned(&text);
        if !accepted(&text, reply, work, interrupted, !words.is_empty())
            || self
                .journal
                .saved(turn)?
                .is_some_and(|s| unconfirmed(&s.effects))
        {
            return Ok(());
        }
        let named = self.find_task(turn, record.seq, named_task)?;
        let named = named.map_or(words, |task| vec![task]);
        self.append(
            Some(turn),
            ChatItem::EffectStarted {
                operation: OPERATION.into(),
            },
            Durability::Sync,
        )?;
        let result = host.track(&job.context, &text, turn, &named);
        self.tracking_receipt(turn, &result)
    }

    fn tracking_receipt(&mut self, turn: &str, result: &Result<u32, String>) -> Result<(), String> {
        let receipt = match result {
            Ok(task) => serde_json::json!({"task": task, "auto": true}),
            Err(error) => serde_json::json!({"untracked": refusal(error)}),
        };
        self.append(
            Some(turn),
            ChatItem::EffectEnded {
                operation: OPERATION.into(),
                success: result.is_ok(),
                receipt: Some(receipt.to_string()),
            },
            Durability::Sync,
        )
    }

    /// Finish a claimed write before resuming, or record accepted work that
    /// will wait for the owner after an interruption.
    pub(super) fn track_waiting(&mut self, host: &dyn Host, turn: &str) -> Result<(), String> {
        if self.selection.before_clear(turn)
            || self.active.is_some()
            || self.queue.iter().any(|job| job.continuing)
        {
            return Ok(());
        }
        let Some(saved) = self.journal.saved(turn)? else {
            return Ok(());
        };
        let record = saved.record;
        let Some(caller) = saved
            .origin
            .and_then(|o| o.caller(&self.change, &self.space, false))
        else {
            return Ok(());
        };
        let c = Context {
            workspace: self.workspace.clone(),
            space: self.space.clone(),
            activation: self.change.activation_epoch,
            caller,
        };
        let page = self.journal.page(None)?;
        // The person had already stopped it.
        let stopped = page.records.iter().any(|r| {
            r.turn.as_deref() == Some(turn)
                && matches!(&r.item, ChatItem::Turn { reason: Some(reason), .. } if reason == "manual")
        });
        let Some(text) = self.request_text(&record, turn)? else {
            return Ok(());
        };
        if stopped
            || unconfirmed(&saved.effects)
            || record.source == "automatic"
            || !saved.tracking && !accepted(&text, "", &Work::default(), true, false)
            || !host.policy(&c, record.engine)?.mcp
        {
            return Ok(());
        }
        let named = self.find_task(turn, record.seq, named_task)?;
        let named = named.map_or_else(|| mentioned(&text), |task| vec![task]);
        let result = host.track(&c, &text, turn, &named);
        if saved.tracking {
            return self.tracking_receipt(turn, &result);
        }
        let error = match result {
            Ok(task) => return journal::restart::tracked(&mut *self.journal, record, task),
            Err(error) => error,
        };
        let summary = match refusal(&error) {
            "queue_full" => "Interrupted request not tracked. The task list is full.",
            "not_granted" => "Interrupted request not tracked. Its device may not add tasks.",
            _ => return Ok(()),
        };
        let told = page.records.iter().any(
            |r| matches!(&r.item, ChatItem::Worker { summary: known, .. } if known == summary),
        );
        if !told {
            let item = ChatItem::Worker {
                run: String::new(),
                task: None,
                summary: summary.into(),
            };
            self.append(None, item, Durability::Sync)?;
        }
        Ok(())
    }

    /// The words of a request without a task. An answer belongs to the task
    /// that asked.
    fn request_text(&self, record: &ChatRecord, turn: &str) -> Result<Option<String>, String> {
        let (Some(request), ChatItem::User { text, .. }) = (&record.request, &record.item) else {
            return Ok(None);
        };
        let text = own_words(text);
        if wake::bound(request)
            || text.trim().is_empty()
            || self.task_of(turn, record.seq)?.is_some()
        {
            return Ok(None);
        }
        Ok(Some(text.into()))
    }

    /// What a continued turn is told about its task. The turn may have begun
    /// before the task rules existed, and its input no longer holds the request.
    pub(super) fn continued_task(&self, turn: &str, first: u64, about: Option<u32>) -> String {
        let known = self.task_of(turn, first);
        match known.map(|task| task.or(about.map(u64::from))) {
            Ok(Some(task)) => format!("\nThis request belongs to task #{task}. Reuse it."),
            Ok(None) => {
                "\nNo task is recorded for this request (Goal). Unless it is a plain question, \
                first reuse its open task or create one with doneMeans, then continue."
                    .into()
            }
            // The task rules still apply without this hint.
            Err(_) => String::new(),
        }
    }

    fn task_of(&self, turn: &str, first: u64) -> Result<Option<u64>, String> {
        self.find_task(turn, first, bound_task)
    }

    /// The last task that a record of this turn tells.
    fn find_task(
        &self,
        turn: &str,
        first: u64,
        read: fn(&ChatRecord) -> Option<u64>,
    ) -> Result<Option<u64>, String> {
        let mut before = None;
        loop {
            let page = self.journal.page(before)?;
            let task = page
                .records
                .iter()
                .rev()
                .filter(|r| r.turn.as_deref() == Some(turn))
                .find_map(read);
            if task.is_some() {
                return Ok(task);
            }
            before = page.next_before.filter(|seq| *seq > first);
            if before.is_none() {
                return Ok(None);
            }
        }
    }
}

fn bound_task(record: &ChatRecord) -> Option<u64> {
    let ChatItem::EffectEnded {
        receipt: Some(receipt),
        success: true,
        ..
    } = &record.item
    else {
        return None;
    };
    serde_json::from_str::<serde_json::Value>(receipt).ok()?["task"].as_u64()
}

/// The task a tool call was for, also when it was refused.
fn named_task(record: &ChatRecord) -> Option<u64> {
    let ChatItem::EffectEnded { operation, .. } = &record.item else {
        return None;
    };
    let (_, target) = operation.split_once(' ')?;
    target.strip_prefix("task #")?.parse().ok()
}

/// The one task that an ordinary message names. A call that would make another
/// one is held to it. An answer or a comment has its task already.
pub(super) fn about(request: &str, text: &str) -> Option<u32> {
    if wake::bound(request) || request.starts_with("wake/") {
        return None;
    }
    let [task] = mentioned(own_words(text))[..] else {
        return None;
    };
    task.try_into().ok()
}

/// The tasks that the person's words name.
fn mentioned(request: &str) -> Vec<u64> {
    let request = request.to_lowercase();
    let (mut before, mut found) = ("", vec![]);
    for word in request.split_whitespace() {
        let word = word.trim_matches(|c: char| !c.is_alphanumeric() && c != '#');
        let number = match word.strip_prefix('#') {
            Some(_) if matches!(before, "pr" | "mr" | "request" | "issue") => None,
            Some(number) => number.parse().ok(),
            None if matches!(before, "task" | "tugas") => word.parse().ok(),
            None => None,
        };
        found.extend(number.filter(|n| !found.contains(n)));
        before = word;
    }
    found
}

#[cfg(test)]
#[path = "tracking_tests.rs"]
pub(super) mod tests;
