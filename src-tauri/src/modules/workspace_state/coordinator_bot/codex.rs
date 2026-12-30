use super::engine::{Adapter, Start, Stream};

#[cfg(unix)]
pub(super) mod launcher;
#[cfg(unix)]
pub(super) mod process;
#[cfg(unix)]
pub(super) mod protocol;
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
    ) -> Result<(std::path::PathBuf, tempfile::TempDir), String>;
}

#[cfg(unix)]
pub(super) static LAUNCHER: std::sync::OnceLock<Box<dyn IsolatedLauncher>> =
    std::sync::OnceLock::new();

const UNAVAILABLE: &str = "engine_unavailable";

impl Codex {
    // Neither initialize nor a read-only sandbox attests tool isolation or proof delivery.
    // Only a host-verified launcher may supply an isolated transport.
    pub(super) fn available(&self) -> bool {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        super::launch::register();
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
            let (executable, directory) = launcher.prepare(&request.key)?;
            let bridge = request
                .bridge
                .map(|proof| proof.launch(&request.app).map(launcher::Bridge))
                .transpose()?;
            launcher::launch(
                &executable,
                directory,
                bridge,
                request.model,
                request.context,
                request.input,
            )
        }
        #[cfg(not(unix))]
        {
            drop(request);
            Err(UNAVAILABLE.into())
        }
    }
}

/// The rules go into `developerInstructions` of `thread/start`.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) fn full(mut l: super::full::Launch) -> Result<Box<dyn Stream>, String> {
    l.cmd.arg("app-server");
    let chat_only = l.bridge.is_none();
    let mut io = process::Transport::owned(l.cmd)?;
    io.bridge = Some((l.bridge, l.dir));
    Ok(Box::new(protocol::Session::open(
        io, chat_only, l.model, l.context, l.input,
    )?))
}
