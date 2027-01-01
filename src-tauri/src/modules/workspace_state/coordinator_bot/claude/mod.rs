use super::engine::{Adapter, Start, Stream};

pub(super) struct Claude;
const UNAVAILABLE: &str = "engine_unavailable";

#[cfg(unix)]
pub(super) mod process;
#[cfg(unix)]
mod protocol;
#[cfg(all(test, unix))]
mod steps_tests;
#[cfg(all(test, unix))]
mod tests;

// Verification is provider-specific. A verified Codex supervisor cannot attest Claude.
#[cfg(unix)]
pub(super) trait Launcher: super::codex::IsolatedLauncher {
    /// Atomically mount only this exact transcript in the prepared sandbox.
    /// False means a clean sandbox with no provider history.
    fn restore_private(&self, key: &super::TurnKey, thread: &str) -> Result<bool, String>;
}

#[cfg(unix)]
pub(super) static LAUNCHER: std::sync::OnceLock<Box<dyn Launcher>> = std::sync::OnceLock::new();

impl Claude {
    pub(super) fn available(&self) -> bool {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        super::launch::register();
        #[cfg(unix)]
        {
            LAUNCHER.get().is_some_and(|l| l.available())
        }
        #[cfg(not(unix))]
        {
            false
        }
    }
}

impl Adapter for Claude {
    fn start(&self, request: Start) -> Result<Box<dyn Stream>, String> {
        #[cfg(unix)]
        {
            let launcher = LAUNCHER
                .get()
                .filter(|l| l.available())
                .ok_or(UNAVAILABLE)?;
            let (program, dir) = launcher.prepare(&request.key)?;
            let resume = match request.resume {
                Some(thread) if launcher.restore_private(&request.key, &thread)? => Some(thread),
                _ => None,
            };
            let bridge = request
                .bridge
                .map(|proof| {
                    proof
                        .launch(&request.app)
                        .map(super::codex::launcher::Bridge)
                })
                .transpose()?;
            process::launch(
                &program,
                dir,
                bridge,
                request.model,
                request.context,
                request.input,
                resume,
            )
        }
        #[cfg(not(unix))]
        {
            drop(request);
            Err(UNAVAILABLE.into())
        }
    }
}
