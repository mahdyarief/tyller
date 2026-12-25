//! Full-app web remote bridge: policy, relay sessions, invoke, callbacks, and schemes.

pub mod audit;
pub mod callbacks;
pub mod download;
pub mod invoke;
pub mod scoped;
#[cfg(all(test, feature = "web-remote-live-tests"))]
mod live_tests;
pub mod policy;
pub mod proxy;
pub mod schemes;
pub mod serve;
pub mod sessions;
pub mod transfers;
pub mod upload;
