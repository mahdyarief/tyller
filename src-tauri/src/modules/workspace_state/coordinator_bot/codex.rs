use super::engine::{Adapter, Start, Stream};

#[cfg(unix)]
mod process;
#[cfg(unix)]
mod protocol;
#[cfg(all(test, unix))]
mod tests;

pub struct Codex;

// Integration may register this only after verifying a private bridge and an isolated
// runtime with no shell, file changes, tool networking, ambient plugins or MCP.
#[cfg(unix)]
pub(super) trait IsolatedLauncher: Send + Sync {
    fn available(&self) -> bool;
    fn prepare(
        &self,
        key: &super::TurnKey,
        proof: super::grant::LaunchProof,
    ) -> Result<std::process::Command, String>;
}

#[cfg(unix)]
pub(super) static LAUNCHER: std::sync::OnceLock<Box<dyn IsolatedLauncher>> =
    std::sync::OnceLock::new();

const UNAVAILABLE: &str = "engine_unavailable";

impl Codex {
    // Neither initialize nor a read-only sandbox attests tool isolation or proof delivery.
    // Only a host-verified launcher may supply an isolated transport.
    pub(super) fn available(&self) -> bool {
        #[cfg(unix)]
        {
            LAUNCHER.get().is_some_and(|launcher| launcher.available())
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

impl Adapter for Codex {
    fn start(&self, request: Start) -> Result<Box<dyn Stream>, String> {
        #[cfg(unix)]
        {
            let launcher = LAUNCHER
                .get()
                .filter(|l| l.available())
                .ok_or(UNAVAILABLE)?;
            let command = launcher
                .prepare(&request.key, request.bridge)
                .map_err(|_| UNAVAILABLE)?;
            if !std::path::Path::new(command.get_program()).is_absolute()
                || !command
                    .get_current_dir()
                    .is_some_and(std::path::Path::is_absolute)
                || command.get_args().next().is_some()
            {
                return Err(UNAVAILABLE.into());
            }
            let transport = process::Transport::spawn(command)?;
            Ok(Box::new(protocol::Session::open(
                transport,
                request.model,
                request.context,
                request.input,
            )?))
        }
        #[cfg(not(unix))]
        {
            drop(request);
            Err(UNAVAILABLE.into())
        }
    }
}
