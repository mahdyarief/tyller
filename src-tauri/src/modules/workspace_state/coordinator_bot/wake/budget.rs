//! How many turns may start by themselves. A used up limit is no decision for the
//! owner: it has room again at a known time, and the work goes on then.
use super::*;

const DAILY: &str = "Daily limit reached";
const HOURLY: &str = "Hourly limit reached";

#[cfg(test)]
thread_local! {
    /// The time of a test that moves its own clock, else the real one.
    pub(super) static CLOCK: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

pub(super) fn now() -> u64 {
    #[cfg(test)]
    if let Some(time) = CLOCK.get() {
        return time;
    }
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Why something waits and when it goes on, in words for the person.
pub(super) fn wait(why: &str, end: u64, time: u64) -> String {
    match end.saturating_sub(time).div_ceil(60) {
        0 => format!("{why}, it goes on now"),
        left => format!("{why}, it goes on in about {left} min"),
    }
}

impl State {
    pub(super) fn used(&self, time: u64, window: u64) -> u32 {
        self.spent
            .iter()
            .filter(|t| time.saturating_sub(**t) < window)
            .count() as u32
    }

    /// One background turn counts toward the limits.
    pub(super) fn spend(&mut self, at: u64) {
        self.spent.retain(|t| at.saturating_sub(*t) < 86400);
        self.spent.push(at);
    }

    pub(super) fn limit(&self, time: u64) -> Option<&'static str> {
        if self.used(time, 86400) >= self.daily {
            Some(DAILY)
        } else if self.used(time, 3600) >= self.hourly {
            Some(HOURLY)
        } else {
            None
        }
    }

    /// When a used up limit has room again. Any other hold has no known end.
    pub(super) fn room_at(&self, why: &str, time: u64) -> Option<u64> {
        let (window, max) = match why {
            DAILY => (86400, self.daily),
            HOURLY => (3600, self.hourly),
            _ => return None,
        };
        let mut used: Vec<_> = self.spent.iter().map(|at| at + window).collect();
        used.retain(|end| *end > time);
        used.sort_unstable();
        used.get(used.len().checked_sub(max.max(1) as usize)?)
            .copied()
    }

    /// When the turn after `ahead` others may start, by what the limits hold now.
    pub(super) fn turn_at(&self, ahead: usize, time: u64) -> u64 {
        let ends = [(3600, self.hourly), (86400, self.daily)].map(|(window, max)| {
            let mut used: Vec<_> = self.spent.iter().map(|at| at + window).collect();
            used.retain(|end| *end > time);
            used.sort_unstable();
            let after = (used.len() + ahead).checked_sub(max.max(1) as usize)?;
            used.get(after).or(used.last()).copied()
        });
        ends.into_iter().flatten().max().unwrap_or(time)
    }

    /// Automatic turns wait for a limit, not for a person.
    pub(super) fn waits_for_room(&self) -> bool {
        matches!(self.paused.as_deref(), Some(DAILY | HOURLY))
    }

    /// Why automatic turns are paused, with the end when it has one.
    pub(super) fn pause_text(&self, time: u64) -> Option<String> {
        let why = self.paused.as_ref()?;
        let end = self.room_at(why, time);
        Some(end.map_or_else(|| why.clone(), |end| wait(why, end, time)))
    }

    /// Goes on by itself once the limit has room. Tells whether it did.
    pub(super) fn reopen(&mut self, time: u64) -> bool {
        let over = self.waits_for_room() && self.limit(time).is_none();
        if over {
            self.paused = None;
        }
        over
    }
}
