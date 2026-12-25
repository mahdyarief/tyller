//! SSH connections: one per host, shared by the whole app.

pub mod commands;
pub mod connector;
pub mod git_watch;
pub mod machine;
pub mod registry;
pub mod ssh_config;
pub mod watch;

#[cfg(test)]
pub(crate) mod testing;

#[cfg(test)]
mod assets_tests;
#[cfg(test)]
mod authorize_tests;
#[cfg(test)]
mod download_tests;
#[cfg(test)]
mod fs_tests;
#[cfg(test)]
mod git_tests;
#[cfg(test)]
mod live_server_tests;
#[cfg(test)]
mod registry_tests;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod shell_tests;
#[cfg(test)]
mod watch_tests;
