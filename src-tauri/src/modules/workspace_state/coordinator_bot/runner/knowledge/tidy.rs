//! Takes older notes away for a tidy run and puts them back on undo.
use super::*;
use memory::review::{record, restore, retire, runs, Pair, Run, Why};

pub(super) const TOKEN: &str = "tidy-";

impl Writer {
    /// The record is on disk before a note goes, so a change can always be undone.
    pub(in super::super) fn tidy_notes(
        &mut self,
        mut run: Run,
        picks: Vec<(Pair, Why)>,
    ) -> Result<(), String> {
        let dir = journal::directory(&self.workspace, &self.space)?;
        let doc = Document::load(&dir, "index")?;
        let (text, gone) = retire(&doc.text, picks);
        if gone.is_empty() {
            if run.result == "Read" {
                run.result = "Nothing to tidy".into();
            }
            return record(&dir, run);
        }
        run.result = format!("{} of {} notes", gone.len(), doc.text.lines().count());
        run.gone = gone;
        record(&dir, run.clone())?;
        self.save_document(&dir, doc, &text, By::Tidy(&run))?;
        Ok(())
    }

    pub(super) fn undo_tidy(&mut self, dir: &Path, id: &str) -> Result<Document, String> {
        let known = runs(dir)?.into_iter().find(|r| r.id == id && !r.undone);
        let mut run = known.filter(|r| !r.gone.is_empty()).ok_or(CONFLICT)?;
        run.gone.retain(|(pair, _)| {
            self.memory.redact(&pair.older) == pair.older
                && self.memory.redact(&pair.newer) == pair.newer
        });
        if run.gone.is_empty() {
            return Err(CONFLICT.into());
        }
        let doc = Document::load(dir, "index")?;
        let text = restore(&doc.text, &run);
        let saved = self.save_document(dir, doc, &text, By::Undo)?;
        run.undone = true;
        record(dir, run)?;
        Ok(saved)
    }
}

/// What went, for the line in the chat.
pub(super) fn told(run: &Run) -> String {
    let mut text = String::new();
    for (pair, why) in &run.gone {
        let why = match why {
            Why::Same => "said again later",
            Why::Replaced => "replaced later",
        };
        let part = format!("“{}” ({why})", memory::fact(&pair.older));
        if text.len() + part.len() > 480 {
            text.push_str(" …");
            break;
        }
        if !text.is_empty() {
            text.push_str(", ");
        }
        text.push_str(&part);
    }
    if text == " …" {
        text = format!("{} notes", run.gone.len());
    }
    text
}
