//! Pure bounded handoff mailbox for targeted coordination between workers.
//!
//! Standalone bookkeeping only: no I/O, no clock, no PTY writes and no new
//! dependencies. A message is addressed to exactly one recipient and is never
//! injected into a terminal; the host validates run identity and scope and
//! passes trusted sender/recipient ids. A result reference is lexically
//! validated: an absolute root plus an optional relative path confined inside
//! it. The host still confirms the root on disk.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use super::{validate_text, RegistryError};

pub(crate) const MAX_RECIPIENTS: usize = super::MAX_ACTIVE_WORKERS_PER_SPACE + 1;
pub(crate) const MAX_MESSAGES_PER_RECIPIENT: usize = 32;
const MAX_ID_BYTES: usize = super::MAX_ID_BYTES;
const MAX_TEXT_BYTES: usize = 2048;
const MAX_PATH_BYTES: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResultRef {
    pub root: String,
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Message {
    pub sender: String,
    pub recipient: String,
    pub request_id: String,
    pub text: String,
    pub result: Option<ResultRef>,
    /// Cancelled by a takeover: kept for the panel and for retries, no longer
    /// delivered to the worker.
    pub withdrawn: bool,
    pub question_revision: Option<u32>,
}

#[derive(Debug)]
pub(crate) struct Question {
    pub coordinator: bool,
    pub choices: Vec<String>,
    pub suggested_index: Option<u32>,
}

#[derive(Debug, Default)]
pub(crate) struct Mailbox {
    pub pending: Option<Question>,
    /// Text arrived since the worker last opened its inbox.
    pub unread: bool,
    inboxes: BTreeMap<String, Vec<Message>>,
}

impl Mailbox {
    /// Deliver one targeted message. Inboxes are created on first delivery and
    /// capped by `MAX_RECIPIENTS`; a full inbox drops its oldest message.
    #[cfg(test)]
    pub(crate) fn send(
        &mut self,
        sender: &str,
        recipient: &str,
        request_id: &str,
        text: &str,
        root: Option<&str>,
        path: Option<&str>,
    ) -> Result<Message, RegistryError> {
        self.deliver(sender, recipient, request_id, text, (root, path), None)
    }

    pub(crate) fn deliver(
        &mut self,
        sender: &str,
        recipient: &str,
        request_id: &str,
        text: &str,
        (root, path): (Option<&str>, Option<&str>),
        question_revision: Option<u32>,
    ) -> Result<Message, RegistryError> {
        validate_text(sender, MAX_ID_BYTES)?;
        validate_text(recipient, MAX_ID_BYTES)?;
        validate_text(request_id, MAX_ID_BYTES)?;
        validate_text(text, MAX_TEXT_BYTES)?;
        if sender == recipient {
            return Err(RegistryError::InvalidParams);
        }
        let result = validate_result(root, path)?;
        if !self.inboxes.contains_key(recipient) && self.inboxes.len() >= MAX_RECIPIENTS {
            return Err(RegistryError::Capacity);
        }
        let message = Message {
            sender: sender.to_owned(),
            recipient: recipient.to_owned(),
            request_id: request_id.to_owned(),
            text: text.to_owned(),
            result,
            withdrawn: false,
            question_revision,
        };
        let inbox = self.inboxes.entry(recipient.to_owned()).or_default();
        if let Some(existing) = inbox
            .iter()
            .find(|entry| entry.sender == message.sender && entry.request_id == message.request_id)
        {
            return if existing.text == message.text
                && existing.result == message.result
                && existing.question_revision == question_revision
                && !existing.withdrawn
            {
                Ok(existing.clone())
            } else {
                Err(RegistryError::IdempotencyConflict)
            };
        }
        if inbox.len() >= MAX_MESSAGES_PER_RECIPIENT {
            inbox.remove(0);
        }
        inbox.push(message.clone());
        self.unread = true;
        Ok(message)
    }

    pub(crate) fn withdraw_all(&mut self) {
        self.pending = None;
        for message in self.inboxes.values_mut().flatten() {
            message.withdrawn = true;
        }
    }

    pub(crate) fn list(&self, recipient: &str) -> Result<Vec<Message>, RegistryError> {
        validate_text(recipient, MAX_ID_BYTES)?;
        Ok(self.inboxes.get(recipient).cloned().unwrap_or_default())
    }
}

fn validate_result(
    root: Option<&str>,
    path: Option<&str>,
) -> Result<Option<ResultRef>, RegistryError> {
    let root = match root {
        Some(root) => root,
        None if path.is_none() => return Ok(None),
        None => return Err(RegistryError::InvalidParams),
    };
    validate_text(root, MAX_PATH_BYTES)?;
    let root_path = Path::new(root);
    let root_ok = root_path.is_absolute()
        && root_path.components().all(|component| {
            matches!(
                component,
                Component::Prefix(_) | Component::RootDir | Component::Normal(_)
            )
        });
    if !root_ok || root.split(std::path::is_separator).any(|s| s == ".") {
        return Err(RegistryError::InvalidParams);
    }
    if let Some(path) = path {
        validate_text(path, MAX_PATH_BYTES)?;
        let rel = Path::new(path);
        let mut has_normal = false;
        for component in rel.components() {
            match component {
                Component::Normal(_) => has_normal = true,
                _ => return Err(RegistryError::InvalidParams),
            }
        }
        if rel.is_absolute() || !has_normal || path.split(std::path::is_separator).any(|s| s == ".")
        {
            return Err(RegistryError::InvalidParams);
        }
    }
    Ok(Some(ResultRef {
        root: root.to_owned(),
        path: path.map(str::to_owned),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    const ROOT: &str = "C:/workspace/results";
    #[cfg(not(windows))]
    const ROOT: &str = "/workspace/results";

    fn send_plain(
        mailbox: &mut Mailbox,
        sender: &str,
        recipient: &str,
        request_id: &str,
        text: &str,
    ) -> Result<Message, RegistryError> {
        mailbox.send(sender, recipient, request_id, text, None, None)
    }

    #[test]
    fn mailbox_delivers_targeted_message_only_to_recipient() {
        let mut mailbox = Mailbox::default();
        let sent = mailbox
            .send(
                "coord",
                "worker-a",
                "req-1",
                "results ready",
                Some(ROOT),
                Some("worker-a/summary.md"),
            )
            .unwrap();
        assert_eq!(sent.sender, "coord");
        assert_eq!(sent.recipient, "worker-a");
        assert_eq!(
            sent.result,
            Some(ResultRef {
                root: ROOT.to_owned(),
                path: Some("worker-a/summary.md".to_owned()),
            })
        );
        assert_eq!(mailbox.list("worker-a").unwrap(), vec![sent]);
        assert!(mailbox.list("worker-b").unwrap().is_empty());
    }

    #[test]
    fn mailbox_rejects_invalid_identity_text_and_self_send() {
        let mut mailbox = Mailbox::default();
        for bad in ["", " padded ", "esc\u{1b}[31m", "line\nbreak", "nul\0"] {
            assert_eq!(
                send_plain(&mut mailbox, "coord", "worker-a", "req-1", bad).unwrap_err(),
                RegistryError::InvalidParams
            );
        }
        assert_eq!(
            send_plain(&mut mailbox, "worker-a", "worker-a", "req-1", "self").unwrap_err(),
            RegistryError::InvalidParams
        );
        let oversized = "x".repeat(MAX_TEXT_BYTES + 1);
        assert_eq!(
            send_plain(&mut mailbox, "coord", "worker-a", "req-1", &oversized).unwrap_err(),
            RegistryError::InvalidParams
        );
        assert_eq!(
            mailbox.list(" padded ").unwrap_err(),
            RegistryError::InvalidParams
        );
    }

    #[test]
    fn mailbox_deduplicates_request_id_and_rejects_content_change() {
        let mut mailbox = Mailbox::default();
        let first = send_plain(&mut mailbox, "coord", "worker-a", "req-1", "same").unwrap();
        let retry = send_plain(&mut mailbox, "coord", "worker-a", "req-1", "same").unwrap();
        assert_eq!(first, retry);
        assert_eq!(mailbox.list("worker-a").unwrap().len(), 1);
        assert_eq!(
            send_plain(&mut mailbox, "coord", "worker-a", "req-1", "changed").unwrap_err(),
            RegistryError::IdempotencyConflict
        );
        assert_eq!(mailbox.list("worker-a").unwrap().len(), 1);
        send_plain(
            &mut mailbox,
            "worker-b",
            "worker-a",
            "req-1",
            "other sender",
        )
        .unwrap();
        assert_eq!(mailbox.list("worker-a").unwrap().len(), 2);
    }

    #[test]
    fn mailbox_limits_recipients_and_inbox_size() {
        let mut mailbox = Mailbox::default();
        for index in 0..MAX_RECIPIENTS {
            let recipient = format!("worker-{index}");
            send_plain(&mut mailbox, "coord", &recipient, "req-1", "hello").unwrap();
        }
        assert_eq!(
            send_plain(&mut mailbox, "coord", "worker-extra", "req-1", "hello").unwrap_err(),
            RegistryError::Capacity
        );
        send_plain(&mut mailbox, "coord", "worker-0", "req-2", "still allowed").unwrap();

        let mut inbox = Mailbox::default();
        for index in 0..=MAX_MESSAGES_PER_RECIPIENT {
            send_plain(
                &mut inbox,
                "coord",
                "worker-a",
                &format!("req-{index}"),
                &format!("message {index}"),
            )
            .unwrap();
        }
        let messages = inbox.list("worker-a").unwrap();
        assert_eq!(messages.len(), MAX_MESSAGES_PER_RECIPIENT);
        assert_eq!(messages.first().unwrap().request_id, "req-1");
        assert_eq!(
            messages.last().unwrap().request_id,
            format!("req-{MAX_MESSAGES_PER_RECIPIENT}")
        );
    }

    #[test]
    fn mailbox_checks_result_root_and_relative_path() {
        let mut mailbox = Mailbox::default();
        mailbox
            .send(
                "coord",
                "worker-a",
                "r1",
                "root only",
                Some(ROOT),
                Some("a/b.txt"),
            )
            .unwrap();
        let cases: [(Option<&str>, Option<&str>); 7] = [
            (None, Some("results/a.md")),
            (Some("relative/root"), None),
            (Some("/workspace/../etc"), None),
            (Some("/workspace/./results"), None),
            (Some(ROOT), Some("/etc/passwd")),
            (Some(ROOT), Some("../escape.md")),
            (Some(ROOT), Some("./inside")),
        ];
        for (index, (root, path)) in cases.iter().enumerate() {
            let request_id = format!("bad-{index}");
            assert_eq!(
                mailbox
                    .send("coord", "worker-a", &request_id, "bad ref", *root, *path)
                    .unwrap_err(),
                RegistryError::InvalidParams,
                "case {index}: root={root:?} path={path:?}"
            );
        }
        let only_root = mailbox
            .send("coord", "worker-a", "r2", "root only", Some(ROOT), None)
            .unwrap();
        assert_eq!(
            only_root.result,
            Some(ResultRef {
                root: ROOT.to_owned(),
                path: None,
            })
        );
    }
}
