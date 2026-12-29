//! Whether a finished reply left accepted work without a task. The tool
//! receipts of a turn bind the person's request to the task it created or
//! reused; a turn without one is marked, and the chat offers to track it.
use super::*;

/// The reason on a completed turn. The chat reads it, never the engine.
const UNTRACKED: &str = "untracked";

/// Native and bridge tools that always change files. A shell may only look.
pub(super) fn edits(tool: &str) -> bool {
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

fn accepted(request: &str, reply: &str, edited: bool) -> bool {
    edited
        || asks_for_work(request).unwrap_or_else(|| {
            let reply = reply.to_lowercase();
            PROMISE.iter().any(|words| reply.contains(words))
        })
}

impl Writer {
    pub(super) fn untracked(
        &self,
        job: &Job,
        reply: &str,
        edited: bool,
    ) -> Result<Option<String>, String> {
        // The journal has the person's words also when a restart replaced the input.
        let Some(ChatRecord {
            request: Some(request),
            item: ChatItem::User { text, .. },
            ..
        }) = self.journal.read(job.seq)?
        else {
            return Ok(None);
        };
        // An answer belongs to the task that asked.
        if request.starts_with("answer/")
            || !accepted(&text, reply, edited)
            || self.task_of(&job.key.turn, job.seq)?.is_some()
        {
            return Ok(None);
        }
        Ok(Some(UNTRACKED.into()))
    }

    /// What a continued turn is told about its task. The turn may have begun
    /// before the task rules existed, and its input no longer holds the request.
    pub(super) fn continued_task(&self, turn: &str, first: u64) -> String {
        match self.task_of(turn, first) {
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
        let mut before = None;
        loop {
            let page = self.journal.page(before)?;
            let task = page
                .records
                .iter()
                .rev()
                .filter(|r| r.turn.as_deref() == Some(turn))
                .find_map(bound_task);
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

#[cfg(test)]
#[path = "tracking_tests.rs"]
mod tests;
