//! File transfers for the web app: their own rate budget, the staging
//! uploads, and the sweeper that removes idle or orphaned staging folders.
//!
//! Transfers never touch the per-device command limiter: a 1 GB upload uses
//! hundreds of chunk requests, and the app's own commands must keep working
//! (and must not 429) while it runs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use hyper::header::{HeaderValue, RETRY_AFTER};
use hyper::{Response, StatusCode};
use tokio::sync::watch;

use super::audit::RateLimiter;
use super::download::DownloadGrants;
use super::upload::UploadState;
use crate::modules::web_remote::devices::DeviceStore;
use crate::modules::web_remote::server::{secure, text, Body};

/// Chunk (and other transfer) requests per 10 s per device.
pub const TRANSFER_RATE_MAX_CALLS: usize = 64;
pub const TRANSFER_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

pub struct Transfers {
    pub uploads: Arc<UploadState>,
    pub downloads: Arc<DownloadGrants>,
    /// Chunk and download requests have their own budget, separate from the
    /// command one.
    pub rate: RateLimiter,
}

impl Transfers {
    pub fn new(uploads: Arc<UploadState>, downloads: Arc<DownloadGrants>) -> Self {
        Self {
            uploads,
            downloads,
            rate: RateLimiter::with_limit(TRANSFER_RATE_MAX_CALLS),
        }
    }

    /// Whether this device may make another transfer request now.
    /// Whether this device may make another transfer request now; a refusal
    /// is a `429` whose `Retry-After` says when the budget has room again.
    pub fn admit(&self, device_id: &str) -> Result<(), Box<Response<Body>>> {
        self.rate
            .admit_at(device_id, Instant::now())
            .map_err(|wait| Box::new(too_busy(wait)))
    }
}

/// `429` with `Retry-After` in whole seconds, rounded up, at least 1.
pub(crate) fn too_busy(wait: Duration) -> Response<Body> {
    let seconds = wait.as_millis().div_ceil(1000).max(1);
    let mut response = secure(text(
        StatusCode::TOO_MANY_REQUESTS,
        "Too many transfer requests; slow down.",
    ));
    if let Ok(value) = HeaderValue::from_str(&seconds.to_string()) {
        response.headers_mut().insert(RETRY_AFTER, value);
    }
    response
}

/// Every minute: drop uploads idle past the timeout, and abort the uploads of
/// a device that lost its `app` grant. A page session ending does not end an
/// upload: a second /app tab replaces the first one's session. The listener
/// stop clears every staging folder.
pub fn spawn_sweeper(
    transfers: Arc<Transfers>,
    devices: Arc<DeviceStore>,
    mut stop: watch::Receiver<bool>,
) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(TRANSFER_SWEEP_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    transfers.uploads.sweep(Instant::now());
                    for device in transfers.uploads.devices() {
                        if !devices.has_app(&device) {
                            transfers.uploads.abort_device(&device);
                        }
                    }
                }
                _ = stop.changed() => {
                    if *stop.borrow() {
                        break;
                    }
                }
            }
        }
        transfers.uploads.clear_all();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn too_busy_rounds_retry_after_up_to_whole_seconds() {
        let header = |wait| {
            too_busy(wait).headers()[RETRY_AFTER]
                .to_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(
            too_busy(Duration::ZERO).status(),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(header(Duration::ZERO), "1");
        assert_eq!(header(Duration::from_millis(1200)), "2");
        assert_eq!(header(Duration::from_secs(10)), "10");
    }
}
