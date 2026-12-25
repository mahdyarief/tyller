//! The PTY engine: spawn a shell, run its reader/writer/waiter threads, keep its
//! output queue and replay log, detect its agent and facts, and build the shell
//! command with the integration it needs.
//!
//! No Tauri type and no async runtime lives here. The app hears from a
//! terminal through [`session::PtyEvents`] and registers its queues through
//! [`sink::PtySink`]; both are traits the app implements.

pub mod agent_detect;
pub mod appimage;
pub mod attachment;
pub mod cwd;
pub mod da_filter;
pub mod facts;
pub mod foreground;
pub mod integration;
pub mod output;
pub mod presentation;
pub mod queue;
pub mod replay;
pub mod session;
pub mod shell_init;
pub mod sink;
pub mod terminal_colors;
#[cfg(unix)]
pub mod unix_reader;
pub mod wake;

#[cfg(windows)]
pub mod job;
