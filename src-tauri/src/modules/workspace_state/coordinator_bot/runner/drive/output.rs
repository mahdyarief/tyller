use super::*;
use std::ops::Range;

/// Calls told apart in one turn. Past this the shape is unknown.
const CALLS: usize = 1024;

#[derive(Default)]
pub(super) struct Output {
    pub(super) thread: Option<String>,
    items: Vec<Item>,
    steps: Vec<Step>,
    // The order of text and tools cannot be trusted.
    unclear: bool,
    pub(super) dirty: bool,
    pub(super) work: tracking::Work,
    bytes: usize,
}

#[derive(Default)]
struct Item {
    id: String,
    body: String,
    done: bool,
    answer: Option<bool>,
}

impl Item {
    fn said(&self, partial: bool) -> &str {
        let partial = partial && !self.done;
        // A following delta can turn the last word into a credential.
        let text = if partial {
            ChatItem::streaming_text(&self.body)
        } else {
            &self.body
        };
        delivery_policy::shown(text, partial)
    }
}

struct Step {
    id: String,
    label: &'static str,
    /// How many messages began before it.
    after: usize,
}

impl Output {
    pub(super) fn update(&mut self, id: String, text: String, done: bool) -> Result<(), String> {
        let index = match self.items.iter().position(|entry| entry.id == id) {
            Some(i) => i,
            None if self.items.len() < 1024 => {
                self.items.push(Item {
                    id,
                    ..Item::default()
                });
                self.items.len() - 1
            }
            None => return Err(BLOCKED.into()),
        };
        let closed = self.steps.last().is_some_and(|step| index < step.after);
        let item = &mut self.items[index];
        if !item.done {
            // A message that grows after a later tool sits on both sides of it.
            self.unclear |= closed && (!done || text != item.body);
            if done {
                self.bytes -= item.body.len();
                item.body.clear();
            }
            self.bytes += text.len();
            if self.bytes > SEGMENT_BYTES {
                return Err(BLOCKED.into());
            }
            item.body.push_str(&text);
            item.done = done;
            self.dirty = true;
        }
        Ok(())
    }

    pub(super) fn step(&mut self, id: Option<String>, label: &'static str) {
        let Some(id) = id else {
            self.unclear = true;
            return;
        };
        if let Some(step) = self.steps.iter_mut().find(|step| step.id == id) {
            // The first report of a call can come before its name.
            if step.label == "tool" {
                step.label = label;
            }
        } else if self.steps.len() < CALLS {
            self.steps.push(Step {
                id,
                label,
                after: self.items.len(),
            });
        } else {
            self.unclear = true;
        }
    }

    pub(super) fn phase(&mut self, id: &str, answer: bool) {
        if let Some(item) = self.items.iter_mut().find(|item| item.id == id) {
            item.answer = Some(answer);
        }
    }

    pub(super) fn offer(&self) -> Option<&str> {
        next_step::split(&self.items.last()?.body, false).1
    }

    fn joined(&self, partial: bool) -> String {
        self.items
            .iter()
            .map(|item| item.said(partial))
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    pub(super) fn visible_text(&self, partial: bool) -> String {
        let text = self.joined(partial);
        let (text, _) = next_step::split(&text, partial);
        if text.trim().is_empty() && partial {
            "…".to_owned()
        } else {
            ChatItem::redact_answer(text)
        }
    }

    /// `shown` is the settled text. Nothing is guessed: when it is not exactly
    /// what the engine wrote, or would not fit in one record, there is no shape.
    fn shape(&self, shown: &str) -> Option<ReplyShape> {
        if self.unclear
            || shown.len() > RECORD_BYTES
            || next_step::split(&self.joined(false), false).0 != shown
        {
            return None;
        }
        let mut next = 0;
        let spans: Vec<_> = self
            .items
            .iter()
            .map(|item| {
                let start = next;
                let end = start + item.said(false).len();
                next = end + 2;
                start.min(shown.len())..end.min(shown.len())
            })
            .collect();
        let answer = self.answer(shown, &spans);
        let whole = answer
            .as_ref()
            .is_none_or(|range| shown[range.clone()].len() == shown.trim().len());
        if self.steps.is_empty() && whole {
            return None;
        }
        let units = |at: usize| shown[..at].encode_utf16().count() as u32;
        Some(ReplyShape {
            version: ReplyShape::VERSION,
            total: self.steps.len() as u32,
            steps: self
                .steps
                .iter()
                .take(ReplyShape::STEPS)
                .map(|step| ReplyStep {
                    label: step.label.into(),
                    at: units(spans.get(step.after).map_or(shown.len(), |span| span.start)),
                })
                .collect(),
            answer: answer.map(|range| ReplyRange {
                start: units(range.start),
                end: units(range.end),
            }),
        })
    }

    fn answer(&self, shown: &str, spans: &[Range<usize>]) -> Option<Range<usize>> {
        let prose = |i: &usize| !shown[spans[*i].clone()].trim().is_empty();
        let find = |from: usize, fits: fn(Option<bool>) -> bool| {
            let last = (from..spans.len())
                .rev()
                .find(|i| fits(self.items[*i].answer) && prose(i))?;
            let first = (from..=last)
                .rev()
                .take_while(|i| fits(self.items[*i].answer))
                .last()?;
            Some(spans[first].start..spans[last].end)
        };
        let mut steps = self.steps.iter().rev();
        let from = steps
            .find(|step| !delivery_policy::aside(step.label))
            .map_or(0, |step| step.after);
        let range = find(0, |answer| answer == Some(true))
            .or_else(|| find(from, |answer| answer != Some(false)))?;
        let text = &shown[range.clone()];
        let start = range.start + text.len() - text.trim_start().len();
        Some(start..start + text.trim().len())
    }

    pub(super) fn write(
        &mut self,
        w: &mut Writer,
        turn: &str,
        partial: bool,
    ) -> Result<(), String> {
        if partial && !self.dirty {
            return Ok(());
        }
        let text = self.visible_text(partial);
        let shape = (!partial).then(|| self.shape(&text)).flatten();
        // Tools without a word still leave a record, to say the answer is missing.
        if self.items.is_empty() && shape.is_none() {
            return Ok(());
        }
        w.append(
            Some(turn),
            ChatItem::Assistant {
                batch: Some(w.change.revision + 1),
                text,
                partial,
                truncated: false,
                shape,
            },
            if partial {
                Durability::Checkpoint
            } else {
                Durability::Sync
            },
        )?;
        self.dirty = false;
        Ok(())
    }
}

/// The settled text and shape of a completed turn with these events.
#[cfg(test)]
pub(in super::super::super) fn settle(
    events: impl IntoIterator<Item = Event>,
) -> (String, Option<ReplyShape>) {
    let mut output = Output::default();
    for event in events {
        match event {
            Event::Delta { item, text } => output.update(item, text, false).unwrap(),
            Event::FinalText { item, text } => output.update(item, text, true).unwrap(),
            Event::Step { id, label } => output.step(id, label),
            Event::Phase { item, answer } => output.phase(&item, answer),
            _ => (),
        }
    }
    let text = output.visible_text(false);
    let shape = output.shape(&text);
    (text, shape)
}

#[test]
fn checkpoints_never_publish_unfinished_credentials() {
    assert_eq!(ChatItem::streaming_text("visible"), "visible");
    assert_eq!(ChatItem::streaming_text("Bearer xyz"), "Bearer ");
    let mut output = Output::default();
    for chunk in ["before sk-", "abc", "defghij", " after "] {
        output.update("a".into(), chunk.into(), false).unwrap();
        let checkpoint = output.visible_text(true);
        assert!(checkpoint.starts_with("before "));
        assert!(!checkpoint.contains("sk-"));
    }
    output.update("b".into(), "second".into(), false).unwrap();
    assert_eq!(
        output.visible_text(false),
        "before [Sensitive output withheld] after \n\nsecond"
    );
}
