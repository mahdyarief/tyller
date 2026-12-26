//! One window waiting for changes.

use std::future::poll_fn;
use std::task::{Poll, Waker};

use serde_json::Value;

use super::{Change, Frame, Inner, PendingChange, Response, StatePoll, TopicValue};

#[derive(Debug, PartialEq, Eq)]
pub enum PollError {
    Closed,
    Outstanding,
}

pub(super) struct CapturedResponse {
    rev: u64,
    pub(super) snapshot: Option<Vec<(String, Option<TopicValue>)>>,
    pending: Vec<(String, PendingChange, usize)>,
}

impl CapturedResponse {
    pub(super) fn into_response(self) -> Response {
        let snapshot = self.snapshot.is_some();
        let frames = if let Some(topics) = self.snapshot {
            topics
                .into_iter()
                .map(|(topic, value)| Frame {
                    topic,
                    rev: self.rev,
                    change: Change::Replace(value.map_or(Value::Null, TopicValue::into_value)),
                })
                .collect()
        } else {
            let previous_rev = self.rev - self.pending.len() as u64;
            self.pending
                .into_iter()
                .enumerate()
                .map(|(index, (topic, change, _))| Frame {
                    topic,
                    rev: previous_rev + index as u64 + 1,
                    change: change.into_change(),
                })
                .collect()
        };
        Response {
            rev: self.rev,
            snapshot,
            frames,
        }
    }
}

impl StatePoll<'_> {
    pub async fn ready(&mut self) -> Result<Response, PollError> {
        poll_fn(|cx| match self.response(Some(cx.waker())) {
            Ok(Some(response)) => Poll::Ready(Ok(response)),
            Ok(None) => Poll::Pending,
            Err(error) => Poll::Ready(Err(error)),
        })
        .await
    }

    pub fn timeout(&mut self) -> Result<Response, PollError> {
        self.response(None)
            .map(|response| response.expect("timeout response"))
    }

    fn response(&mut self, waker: Option<&Waker>) -> Result<Option<Response>, PollError> {
        self.capture(waker)
            .map(|response| response.map(CapturedResponse::into_response))
    }

    pub(super) fn capture(
        &mut self,
        waker: Option<&Waker>,
    ) -> Result<Option<CapturedResponse>, PollError> {
        let mut inner = self.hub.lock();
        let Inner {
            topics,
            private_topics,
            windows,
            ..
        } = &mut *inner;
        let window = windows
            .get_mut(&self.label)
            .filter(|window| window.generation == self.generation)
            .ok_or(PollError::Closed)?;
        let snapshot = window.snapshot || self.since != window.rev || self.since == 0;
        if !snapshot && window.pending.is_empty() {
            if let Some(waker) = waker {
                window.waker = Some(waker.clone());
                return Ok(None);
            }
        }
        window.waker = None;
        let pending = std::mem::take(&mut window.pending);
        let snapshot = if snapshot {
            window.rev += 1;
            let owned = private_topics.get(&self.label);
            Some(
                window
                    .topics
                    .iter()
                    .map(|topic| {
                        let value = owned
                            .and_then(|topics| topics.get(topic))
                            .or_else(|| topics.get(topic))
                            .cloned();
                        (topic.clone(), value)
                    })
                    .collect(),
            )
        } else {
            window.rev += pending.len() as u64;
            None
        };
        window.pending_bytes = 0;
        window.snapshot = false;
        Ok(Some(CapturedResponse {
            rev: window.rev,
            snapshot,
            pending,
        }))
    }
}

impl Drop for StatePoll<'_> {
    fn drop(&mut self) {
        if let Some(window) = self.hub.lock().windows.get_mut(&self.label) {
            if window.generation == self.generation {
                window.waker = None;
                window.polling = false;
            }
        }
    }
}
