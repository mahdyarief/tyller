//! A connection's life, as a pure state machine: events in, the new state
//! and what to do out. Time comes in with the events, so tests drive it with
//! a fake clock.
//!
//! A first connect that fails stays failed, with the reason: the user is
//! looking and decides. A drop after the connection was up reconnects with
//! backoff, without prompting (an automatic attempt may not ask for a
//! password), and stops when retrying cannot help: a refused login retried
//! every 30 s would only get the client banned (fail2ban).

use std::time::{Duration, Instant};

use serde::Serialize;

/// Waits before automatic attempts 1, 2, 3, ...; the last repeats.
pub const BACKOFF: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
    Duration::from_secs(30),
];
pub const HEARTBEAT_EVERY: Duration = Duration::from_secs(15);
/// Missed heartbeats in a row that count as a drop.
pub const HEARTBEAT_MISSES: u32 = 3;

pub fn backoff(retry: u32) -> Duration {
    BACKOFF[(retry as usize).min(BACKOFF.len() - 1)]
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    Idle,
    Connecting,
    Installing {
        bytes: u64,
    },
    Handshaking,
    Ready,
    /// Waiting to try again after a drop; `retry` counts the attempts so far.
    Reconnecting {
        retry: u32,
        #[serde(skip)]
        at: Instant,
        reason: String,
    },
    Failed {
        reason: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Connecting,
    Installing(u64),
    Handshaking,
}

/// Why an attempt failed, as far as retrying goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The network or the server may come back: retry.
    Transient,
    /// Retrying the same way cannot help (a refused login, an unsupported
    /// server, no ssh): stop and show the reason.
    Permanent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The user asks to connect (or to reconnect now).
    Connect,
    /// The user disconnects.
    Disconnect,
    Stage {
        attempt: u64,
        stage: Stage,
    },
    Connected {
        attempt: u64,
    },
    AttemptFailed {
        attempt: u64,
        reason: String,
        failure: Failure,
    },
    /// The live connection ended.
    Dropped {
        reason: String,
    },
    HeartbeatOk,
    HeartbeatMissed,
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// Start attempt `attempt`; `interactive` attempts may prompt.
    Start { attempt: u64, interactive: bool },
    /// End the attempt or connection in hand.
    Close,
}

#[derive(Debug)]
pub struct Machine {
    state: State,
    /// The attempt whose results count; older ones are ignored.
    attempt: u64,
    /// `Some(n)` while the current attempt is automatic retry `n`.
    retry: Option<u32>,
    misses: u32,
}

impl Default for Machine {
    fn default() -> Self {
        Self {
            state: State::Idle,
            attempt: 0,
            retry: None,
            misses: 0,
        }
    }
}

impl Machine {
    pub fn state(&self) -> &State {
        &self.state
    }

    /// When the next `Tick` matters (a scheduled retry), if ever.
    pub fn deadline(&self) -> Option<Instant> {
        match &self.state {
            State::Reconnecting { at, .. } => Some(*at),
            _ => None,
        }
    }

    fn attempting(&self) -> bool {
        matches!(
            self.state,
            State::Connecting | State::Installing { .. } | State::Handshaking
        )
    }

    fn start(&mut self, interactive: bool) -> Vec<Action> {
        self.attempt += 1;
        self.misses = 0;
        self.state = State::Connecting;
        vec![Action::Start {
            attempt: self.attempt,
            interactive,
        }]
    }

    pub fn apply(&mut self, event: Event, now: Instant) -> Vec<Action> {
        match event {
            Event::Connect => match self.state {
                State::Idle | State::Failed { .. } | State::Reconnecting { .. } => {
                    self.retry = None;
                    self.start(true)
                }
                _ => Vec::new(),
            },
            Event::Disconnect => {
                if self.state == State::Idle {
                    return Vec::new();
                }
                self.state = State::Idle;
                self.retry = None;
                // Results of the attempt in flight no longer count.
                self.attempt += 1;
                vec![Action::Close]
            }
            Event::Stage { attempt, stage } if attempt == self.attempt && self.attempting() => {
                self.state = match stage {
                    Stage::Connecting => State::Connecting,
                    Stage::Installing(bytes) => State::Installing { bytes },
                    Stage::Handshaking => State::Handshaking,
                };
                Vec::new()
            }
            Event::Connected { attempt } if attempt == self.attempt && self.attempting() => {
                self.state = State::Ready;
                self.retry = None;
                self.misses = 0;
                Vec::new()
            }
            Event::AttemptFailed {
                attempt,
                reason,
                failure,
            } if attempt == self.attempt && self.attempting() => match (self.retry, failure) {
                (Some(retry), Failure::Transient) => {
                    self.state = State::Reconnecting {
                        retry,
                        at: now + backoff(retry),
                        reason,
                    };
                    vec![Action::Close]
                }
                _ => {
                    self.state = State::Failed { reason };
                    self.retry = None;
                    vec![Action::Close]
                }
            },
            Event::Dropped { reason } if self.state == State::Ready => {
                self.drop_to_reconnect(reason, now)
            }
            Event::HeartbeatOk if self.state == State::Ready => {
                self.misses = 0;
                Vec::new()
            }
            Event::HeartbeatMissed if self.state == State::Ready => {
                self.misses += 1;
                if self.misses >= HEARTBEAT_MISSES {
                    self.drop_to_reconnect(
                        format!(
                            "the server stopped answering ({HEARTBEAT_MISSES} heartbeats missed)"
                        ),
                        now,
                    )
                } else {
                    Vec::new()
                }
            }
            Event::Tick => match &self.state {
                State::Reconnecting { retry, at, .. } if now >= *at => {
                    self.retry = Some(retry + 1);
                    self.start(false)
                }
                _ => Vec::new(),
            },
            // Stale results, and events that do not apply in this state.
            _ => Vec::new(),
        }
    }

    fn drop_to_reconnect(&mut self, reason: String, now: Instant) -> Vec<Action> {
        self.state = State::Reconnecting {
            retry: 0,
            at: now + backoff(0),
            reason,
        };
        self.retry = None;
        vec![Action::Close]
    }
}

#[cfg(test)]
mod tests;
