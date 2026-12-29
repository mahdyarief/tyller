use super::*;

impl State {
    /// Takes the words of forgotten notes out of what still waits.
    pub(in super::super) fn forget(&mut self, words: &memory::Words) {
        for p in &mut self.answers {
            words.clean(&mut p.text);
        }
        self.reminders.forget(words);
        self.look.forget(words);
    }
}
