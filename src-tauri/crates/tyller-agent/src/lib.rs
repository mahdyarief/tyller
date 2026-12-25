//! `tyller-agent`: runs next to the files (on a remote server) and serves one
//! Tyller session's workspace operations over stdin and stdout.

pub mod host;
pub mod log;
pub mod pty;
pub mod roots;
pub mod serve;
pub mod watch;
