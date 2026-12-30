use super::*;
use crate::modules::workspace_state::coordinator_bot::TaskAnswer;
use tyller_control_protocol::bot::questions::{self, Question};

const STALE: &str =
    "This question has changed or was already answered. Check Tasks for the latest question.";
const UPDATE: &str =
    "Open Tasks in the latest version of Tyller to answer each question separately.";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestionRow {
    #[serde(flatten)]
    pub spec: Question,
    pub revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<Selection>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Selection {
    selected: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
}

impl QuestionRow {
    fn accepts(&self, answer: &Selection) -> bool {
        let labels = &answer.selected;
        if let Some(text) = &answer.text {
            return self.spec.allow_text
                && labels.is_empty()
                && text.len() <= 2048
                && !text.trim().is_empty()
                && !text
                    .chars()
                    .any(tyller_control_protocol::public::agents::forbidden);
        }
        !labels.is_empty()
            && (self.spec.multiple || labels.len() == 1)
            && labels.len() <= self.spec.choices.len()
            && labels
                .iter()
                .enumerate()
                .all(|(i, label)| self.spec.choices.contains(label) && !labels[..i].contains(label))
    }

    fn answered(&self) -> bool {
        self.answer.is_some()
    }

    fn line(&self) -> Option<String> {
        let answer = self.answer.as_ref()?;
        let value = match &answer.text {
            Some(text) => format!("{text:?}"),
            None => format!("{:?}", answer.selected),
        };
        Some(format!(
            "[{}] {:?} {}",
            self.spec.id, self.spec.question, value
        ))
    }
}

pub(super) fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<QuestionRow>, D::Error> {
    let rows = Vec::<QuestionRow>::deserialize(d)?;
    if !(1..=questions::MAX_QUESTIONS).contains(&rows.len()) {
        return Err(serde::de::Error::custom("invalid question group"));
    }
    Ok(rows)
}

pub(super) fn revise(old: &Task, args: &Value) -> Result<Vec<QuestionRow>, String> {
    let Some(rows) = args.get("questions") else {
        return Ok(Vec::new());
    };
    if args.get("choices").is_some() || args.get("recommended").is_some() {
        return Err("invalid_params".into());
    }
    let prior = old.decision.as_ref().filter(|_| old.pending());
    if prior.is_some_and(|d| {
        d.confirm || d.next.is_some() || old.flow.as_ref().is_some_and(|f| f.asks_approval(d))
    }) {
        return Err("owner_answer_pending".into());
    }
    let same = prior.filter(|d| args["question"] == d.question && args["context"] == old.note);
    let revision = old.revision.checked_add(1).ok_or(STALE)?;
    let mut result = Vec::new();
    for spec in questions::parse(rows)? {
        let saved = same.and_then(|d| d.questions.iter().find(|q| q.spec == spec));
        result.push(saved.cloned().unwrap_or(QuestionRow {
            spec,
            revision,
            answer: None,
        }));
    }
    // Removing the last unanswered row must never send a turn on the owner's behalf.
    if result.iter().all(QuestionRow::answered) {
        return Err("owner_answer_pending: include an unanswered question".into());
    }
    Ok(result)
}

impl Decision {
    pub(in super::super) fn for_change(
        old: &Task,
        change: &Change,
        status: Status,
    ) -> Option<Self> {
        if let Some(ask) = &change.ask {
            return Some(ask.clone());
        }
        let mut d = old
            .decision
            .clone()
            .filter(|d| d.answer.is_some() || status == Status::NeedsYou)?;
        let context_changed = change.note.as_ref().is_some_and(|n| n != &old.note)
            || change.title.as_ref().is_some_and(|t| t != &old.title)
            || change
                .done_means
                .as_ref()
                .is_some_and(|m| Some(m) != old.done_means.as_ref());
        if old.pending_group() && context_changed {
            d.revision = old.revision.saturating_add(1);
            for row in &mut d.questions {
                row.revision = d.revision;
                row.answer = None;
            }
        }
        Some(d)
    }

    pub fn remaining(&self) -> usize {
        self.questions.iter().filter(|q| !q.answered()).count()
    }

    pub fn answer_text(&self) -> Option<String> {
        let answer = self.answer.as_ref()?;
        if self.questions.is_empty() {
            return Some(answer.clone());
        }
        Some(
            self.questions
                .iter()
                .map(QuestionRow::line)
                .collect::<Option<Vec<_>>>()?
                .join("\n"),
        )
    }

    pub(in super::super) fn row_answer(&self, old: &Decision) -> Option<String> {
        let changed = |q: &&QuestionRow| q.answered() && !old.questions.contains(q);
        self.questions.iter().find(changed)?.line()
    }

    pub(super) fn respond_part(&mut self, ask: &TaskAnswer) -> Result<bool, String> {
        let part = ask.part.as_ref().ok_or(UPDATE)?;
        if !ask.valid_part() || self.confirm || self.next.is_some() || self.closed {
            return Err(STALE.into());
        }
        let row = self
            .questions
            .iter_mut()
            .find(|q| q.spec.id == part.id && q.revision == part.revision && !q.answered())
            .ok_or(STALE)?;
        let answer = Selection {
            selected: part.selected.clone(),
            text: part.text.as_deref().map(|s| s.trim().into()),
        };
        if !row.accepts(&answer) {
            return Err("Choose a valid answer for this question.".into());
        }
        row.answer = Some(answer);
        if self.remaining() > 0 {
            return Ok(false);
        }
        self.answer = Some("All questions answered".into());
        Ok(true)
    }

    pub(in super::super) fn valid_group(&self, revision: u64) -> bool {
        if self.questions.is_empty() {
            return true;
        }
        let specs: Vec<_> = self.questions.iter().map(|q| q.spec.clone()).collect();
        questions::validate(&specs).is_ok()
            && self.choices.is_empty()
            && self.recommended.is_none()
            && !self.closed
            && !self.confirm
            && self.next.is_none()
            && self.revision <= revision
            && self.answer.is_some() == (self.remaining() == 0)
            && self.questions.iter().all(|q| {
                q.revision > 0
                    && q.revision <= self.revision
                    && q.answer.as_ref().is_none_or(|a| q.accepts(a))
            })
    }
}
