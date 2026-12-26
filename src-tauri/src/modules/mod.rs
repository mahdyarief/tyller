pub mod agent;
mod agent_adapters;
pub mod agent_command;
pub mod agent_events;
pub mod agent_install;
pub mod agent_json;
mod agent_notification;
pub mod agent_resume;
pub mod agent_sessions;
pub mod agent_state;
mod agent_tasks;
pub mod agent_updates;
pub(crate) mod agent_usage;
#[cfg(target_os = "macos")]
pub mod app_menu;
#[cfg(feature = "bench")]
pub mod bench;
pub mod control;
pub mod explorer;
pub mod fs;
pub mod git;
pub mod github;
pub mod history;
pub(crate) mod import_old;
pub mod ipc_body;
pub mod live_server;
pub mod lsp;
pub mod mcp_config;
pub mod palette;
pub mod proc;
pub mod pty;
pub mod remote;
pub mod remote_access;
pub mod remote_agent;
pub mod runtime;
pub mod scm;
pub mod settings;
pub mod shell;
pub mod state_stream;
pub(crate) mod stream_admission;
pub mod sysmon;
pub mod turns;
pub mod updater;
pub mod vibrancy;
pub(crate) mod web_remote;
pub mod window_presentation;
pub mod workspace;
pub(crate) mod workspace_state;

#[cfg(test)]
#[path = "ssh_commands_guard_tests.rs"]
mod ssh_commands_guard_tests;
#[cfg(test)]
#[path = "workspace_guard_tests.rs"]
mod workspace_guard_tests;
