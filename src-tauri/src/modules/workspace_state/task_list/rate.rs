//! How often one pane may change tasks.

use super::*;

#[derive(Clone, Debug, Default)]
pub struct Rate {
    stamps: Vec<u64>,
}

impl Rate {
    /// 30 creates and updates a minute per pane. `now` is passed in.
    pub fn allow(&mut self, now: u64) -> bool {
        self.stamps
            .retain(|&t| now.saturating_sub(t) < RATE_WINDOW_MS);
        if self.stamps.len() >= MAX_PER_MINUTE {
            return false;
        }
        self.stamps.push(now);
        true
    }
}
