//! What the bell says about the tasks and the Coordinator of each Space: one
//! row per task and one per chat, which changes in place.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use specta::Type;

use super::{
    AgentNotification, AgentSource, NotificationDelivery, NotificationEffect, NotificationFocus,
    NotificationGroup, NotificationKind, NotificationSettings, NotificationState,
    NotificationTarget, Skipped, HISTORY_AGE_MS, MAX_UNDO,
};

const STALE_MS: u64 = 24 * 60 * 60 * 1_000;
const MAX_WORK: usize = 200;

/// The open question of a task, so the person can answer it from the row.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkQuestion {
    /// Open the task for a group. The bell does not need a copy of its rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub remaining: Option<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub created_at: Option<u64>,
    /// Only the host's current plan question has this context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub approval: Option<WorkPlan>,
    pub revision: u64,
    pub question: String,
    pub choices: Vec<String>,
    pub recommended: Option<String>,
    pub confirm: bool,
    /// The finished task this follows. The last choice stops, the others start work.
    #[serde(default)]
    pub next: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkPlan {
    pub goal: String,
    pub parts: Vec<WorkPlanPart>,
    pub verify: String,
    pub done_means: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
pub struct WorkPlanPart {
    pub work: String,
    pub worker: String,
    pub files: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkNotice {
    pub id: String,
    pub space_id: String,
    pub space_name: String,
    pub activation_epoch: u64,
    /// `None` is the Coordinator chat of the Space.
    pub task: Option<u32>,
    pub revision: u64,
    pub title: String,
    pub note: String,
    /// The state in plain words.
    pub label: String,
    pub kind: NotificationKind,
    pub group: NotificationGroup,
    pub agent: Option<String>,
    pub provider: Option<String>,
    pub question: Option<WorkQuestion>,
    /// Keeps the same alert and navigation target until a task read supplies the question.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub restored_question_revision: Option<u64>,
    /// The terminal that asks, when the task itself does not.
    pub leaf_id: Option<u32>,
    pub at: u64,
    pub read: bool,
}

// Persist the bell row, but rebuild the actionable plan from the task on refresh.
// Never store another copy of its file list in notification history.
pub(super) fn saved_rows<S: serde::Serializer>(
    rows: &[WorkNotice],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeSeq;
    let mut out = serializer.serialize_seq(Some(rows.len()))?;
    for row in rows {
        if row
            .question
            .as_ref()
            .is_some_and(|q| q.approval.is_some() || q.remaining.is_some())
        {
            let mut saved = row.clone();
            saved.restored_question_revision = saved.question.take().map(|q| q.revision);
            out.serialize_element(&saved)?;
        } else {
            out.serialize_element(row)?;
        }
    }
    out.end()
}

impl WorkNotice {
    pub fn key(space: &str, task: Option<u32>) -> String {
        task.map_or(format!("chat:{space}"), |task| {
            format!("task:{space}:{task}")
        })
    }

    pub fn set(&mut self, kind: NotificationKind, label: &str) {
        self.kind = kind;
        self.group = kind.group();
        self.label = label.to_owned();
    }

    pub fn question_revision(&self) -> Option<u64> {
        self.question
            .as_ref()
            .map(|q| q.revision)
            .or(self.restored_question_revision)
    }

    fn stamp_prefix(&self) -> String {
        format!("task:{}:{}:", self.activation_epoch, self.revision)
    }

    /// A new activation or revision can repeat the same label and run. Upgrade a
    /// saved legacy sign without replaying an unchanged or dismissed request.
    fn stamp(&self, sign: String, before: Option<&String>, prior: Option<&Self>) -> (String, bool) {
        if self.task.is_none() || self.group != NotificationGroup::Needs {
            return (sign, false);
        }
        let question = self.question_revision();
        let legacy = before == Some(&sign)
            && prior.is_none_or(|old| {
                old.activation_epoch == self.activation_epoch
                    && old.revision == self.revision
                    && old.question_revision() == question
            });
        let question = question.map(|n| n.to_string()).unwrap_or_default();
        (format!("{}{question}:{sign}", self.stamp_prefix()), legacy)
    }

    fn in_part(&self, space: &str, part: WorkPart) -> bool {
        self.space_id == space && (self.task.is_none()) == (part == WorkPart::Chat)
    }
}

/// A state worth a row. `sign` tells it from the one before.
#[derive(Clone, Debug)]
pub struct WorkItem {
    pub sign: String,
    /// Says less than a terminal that asks: that row stays.
    pub weak: bool,
    pub notice: WorkNotice,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkPart {
    Chat,
    Tasks,
}

/// Everything one read of a Space says about one part of it.
pub struct WorkRead {
    pub space: String,
    pub part: WorkPart,
    pub items: Vec<WorkItem>,
    /// The terminals of its tasks, with the row they belong to. The group says
    /// whether the task is still open.
    pub panes: BTreeMap<u32, WorkNotice>,
}

pub struct WorkClock {
    pub now: u64,
    /// What finished before Tyller started is not news.
    pub since: u64,
}

impl NotificationState {
    pub fn work(&self) -> &[WorkNotice] {
        &self.work
    }

    pub fn is_worker(&self, leaf: u32) -> bool {
        self.work_panes.contains_key(&leaf)
    }

    pub fn work_off(&self) -> bool {
        self.work_off
    }

    /// Takes over what one read says. Returns whether a row changed and the
    /// rows the person has to be told about.
    pub fn read_work(
        &mut self,
        read: WorkRead,
        visible: impl Fn(&WorkNotice) -> bool,
        enabled: bool,
        clock: &WorkClock,
    ) -> (bool, Vec<WorkNotice>) {
        let WorkRead {
            space,
            part,
            items,
            panes,
        } = read;
        if self.work_off || !enabled {
            return (self.forget_work(&space), Vec::new());
        }
        if part == WorkPart::Tasks {
            self.work_panes.retain(|_, row| row.space_id != space);
            self.work_panes.extend(panes);
        }
        let known = self.work_seen.contains_key(&space);
        let seen = self.work_seen.entry(space.clone()).or_default();
        let chat = WorkNotice::key(&space, None);
        let before = seen.clone();
        seen.retain(|id, _| (*id == chat) != (part == WorkPart::Chat));
        let old_rows = self.work.clone();
        let mut old: BTreeMap<String, WorkNotice> = BTreeMap::new();
        self.work.retain(|row| {
            let taken = row.in_part(&space, part);
            if taken {
                old.insert(row.id.clone(), row.clone());
            }
            !taken
        });
        let mut news = Vec::new();
        for WorkItem { sign, weak, notice } in items {
            let row = old.remove(&notice.id);
            let looking = visible(&notice);
            let previous = before.get(&notice.id);
            let (sign, legacy) = notice.stamp(sign, previous, row.as_ref());
            let same = legacy || previous == Some(&sign);
            seen.insert(notice.id.clone(), sign);
            if let Some(row) = row.as_ref().filter(|row| {
                weak && row.leaf_id.is_some() && row.activation_epoch == notice.activation_epoch
            }) {
                self.work.push(row.clone());
                continue;
            }
            if same {
                self.work.extend(row.map(|row| WorkNotice {
                    at: row.at,
                    read: row.read || looking,
                    ..notice
                }));
                continue;
            }
            let fresh = known || notice.at >= clock.since;
            if notice.group == NotificationGroup::New && (looking || !fresh) {
                continue;
            }
            let row = WorkNotice {
                at: if fresh { clock.now } else { notice.at },
                read: looking || !fresh,
                ..notice
            };
            if fresh && !looking {
                news.push(row.clone());
            }
            self.work.push(row);
        }
        // A terminal that asks keeps its row until it works again, its task is
        // closed or it is gone.
        let panes = &self.work_panes;
        self.work.extend(old.into_values().filter(|row| {
            row.leaf_id
                .and_then(|leaf| panes.get(&leaf))
                .is_some_and(|task| {
                    task.group == NotificationGroup::Needs
                        && task.activation_epoch == row.activation_epoch
                        && task.id == row.id
                })
        }));
        self.sort_work();
        (
            self.work != old_rows || self.work_seen.get(&space) != Some(&before),
            news,
        )
    }

    fn sort_work(&mut self) {
        self.work.sort_by(|a, b| {
            (a.group == NotificationGroup::New, b.at, &a.id).cmp(&(
                b.group == NotificationGroup::New,
                a.at,
                &b.id,
            ))
        });
        self.work.truncate(MAX_WORK);
    }

    /// The Space is gone or no longer has tasks.
    pub fn forget_work(&mut self, space: &str) -> bool {
        let rows = self.work.len();
        self.work.retain(|row| row.space_id != space);
        self.work_panes.retain(|_, row| row.space_id != space);
        self.work_seen.remove(space).is_some() || self.work.len() != rows
    }

    pub fn work_spaces(&self) -> Vec<String> {
        self.work_seen.keys().cloned().collect()
    }

    /// The person opened the chat or the tasks: what finished there is no news.
    pub fn saw_work(&mut self, space: &str, part: WorkPart) -> bool {
        self.drop_work(|row| {
            row.in_part(space, part)
                && row.kind != NotificationKind::Attention
                && (part == WorkPart::Chat || row.group == NotificationGroup::New)
        })
    }

    pub fn mute_work(&mut self, muted: bool) -> bool {
        if muted {
            self.work.clear();
            self.work_seen.clear();
            self.work_panes.clear();
        }
        std::mem::replace(&mut self.work_off, muted) != muted
    }

    /// The alert of a worker's terminal belongs to the row of its task. `None`
    /// means it is no worker's.
    pub(super) fn fold(
        &mut self,
        target: &NotificationTarget,
        focus: NotificationFocus,
        settings: NotificationSettings,
        now: u64,
    ) -> Option<Option<NotificationEffect>> {
        let mut row = self.work_panes.get(&target.leaf_id)?.clone();
        // The task itself says how the work ended.
        if target.kind.group() == NotificationGroup::New {
            return Some(None);
        }
        let label = if target.kind == NotificationKind::Error {
            "Failed"
        } else {
            "Needs input"
        };
        row.set(target.kind, label);
        row.leaf_id = Some(target.leaf_id);
        row.at = now;
        row.read = focus.focused && focus.visible;
        self.work.retain(|old| old.id != row.id);
        self.work.push(row.clone());
        self.sort_work();
        Some(Some(row.effect(focus, settings)))
    }

    pub fn mark_work_read(&mut self, sees: impl Fn(&WorkNotice) -> bool) -> bool {
        let mut changed = false;
        for row in self.work.iter_mut().filter(|row| sees(row)) {
            changed |= !std::mem::replace(&mut row.read, true);
        }
        changed
    }

    pub(super) fn drop_work(&mut self, gone: impl Fn(&WorkNotice) -> bool) -> bool {
        let before = self.work.len();
        self.work.retain(|row| !gone(row));
        self.work.len() != before
    }

    /// Clears what is finished; what needs the person goes one by one.
    pub fn clear_work(&mut self, sees: impl Fn(&WorkNotice) -> bool) -> bool {
        self.drop_work(|row| row.group == NotificationGroup::New && sees(row))
    }

    pub fn dismiss_work(&mut self, id: &str, sees: impl Fn(&WorkNotice) -> bool) -> bool {
        self.drop_work(|row| row.id == id && sees(row))
    }

    /// Joins the finished rows to the skip that `token` can undo.
    pub fn skip_work(
        &mut self,
        actor: &str,
        token: &str,
        now: u64,
        sees: impl Fn(&WorkNotice) -> bool,
    ) -> bool {
        let gone = |row: &WorkNotice| row.group == NotificationGroup::New && sees(row);
        let rows: Vec<_> = self.work.iter().filter(|row| gone(row)).cloned().collect();
        if !self.drop_work(gone) {
            return false;
        }
        if let Some(batch) = self.undo.iter_mut().find(|batch| batch.token == token) {
            batch.work = rows;
            return true;
        }
        if self.undo.len() == MAX_UNDO {
            self.undo.pop_front();
        }
        self.undo.push_back(Skipped {
            token: token.to_owned(),
            actor: actor.to_owned(),
            at: now,
            lines: Vec::new(),
            work: rows,
        });
        true
    }

    /// Rows that changed since the skip stay as they are now.
    pub(super) fn undo_work(&mut self, rows: Vec<WorkNotice>) {
        for row in rows {
            if !self.work.iter().any(|now| now.id == row.id) {
                self.work.push(row);
            }
        }
        self.sort_work();
    }

    /// After a start: what needs the person stays, what finished long ago or was
    /// read does not. Terminals have new numbers, so their own rows go.
    pub(super) fn restore_work(&mut self, now: u64) -> bool {
        // Cached choices may predate the approval marker. Only a task read
        // can make the row answerable, even if the first read is delayed.
        for row in &mut self.work {
            row.restored_question_revision = row.question_revision().or_else(|| {
                // Older plan rows kept the question revision only in the alert stamp.
                self.work_seen
                    .get(&row.space_id)?
                    .get(&row.id)?
                    .strip_prefix(&row.stamp_prefix())?
                    .split_once(':')?
                    .0
                    .parse()
                    .ok()
            });
            row.question = None;
        }
        self.drop_work(|row| {
            row.leaf_id.is_some()
                || row.group == NotificationGroup::New
                    && (row.read || now.saturating_sub(row.at) >= STALE_MS)
        })
    }

    pub(super) fn prune_work(&mut self, now: u64) -> bool {
        self.drop_work(|row| {
            row.group == NotificationGroup::New && now.saturating_sub(row.at) >= HISTORY_AGE_MS
        })
    }
}

impl WorkNotice {
    /// How the person hears about it when nobody looks at it.
    pub fn effect(
        &self,
        focus: NotificationFocus,
        settings: NotificationSettings,
    ) -> NotificationEffect {
        let delivery = if focus.focused && focus.visible {
            NotificationDelivery::Bell
        } else if focus.focused {
            NotificationDelivery::Toast
        } else {
            NotificationDelivery::Native
        };
        NotificationEffect {
            notification: AgentNotification {
                target: NotificationTarget {
                    source: AgentSource::Work,
                    agent: self.provider.clone().unwrap_or_default(),
                    kind: self.kind,
                    tab_id: None,
                    leaf_id: 0,
                },
                id: self.id.clone(),
                at: self.at,
                read: self.read,
                group: self.group,
                muted: false,
                title: format!("{} · {}", self.label, self.space_name),
                body: Some(self.title.clone()),
            },
            delivery,
            sound: settings.sound && delivery != NotificationDelivery::Bell,
        }
    }
}

#[cfg(test)]
#[path = "../tests/work.rs"]
mod tests;
