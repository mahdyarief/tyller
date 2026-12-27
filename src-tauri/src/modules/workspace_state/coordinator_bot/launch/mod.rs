//! Native Linux launch profiles. Only the audited builds can be selected.
//! CLI paths, flags, relay and supervisor are never taken from Space settings.
use super::{claude, codex, ChatEngine, TurnKey};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    process::{Command, Stdio},
    sync::OnceLock,
};
use tempfile::TempDir;

const ERROR: &str = "engine_unavailable";
const CODEX_VERIFIED: bool = false;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Confined,
    Cli,
}

// Keep the version gate coupled to the exact tested per-process CLI flags.
// The host appends only grant-filtered Tyller names and a validated model.
fn verified_flags(flags: &[&str]) -> bool {
    format!("{:x}", Sha256::digest(flags.join("\0").as_bytes()))
        == "415f1b9c356fbee48384fc52306c86c60bcf37f1abee24768960b47ae01332dd"
}

struct Profile {
    engine: ChatEngine,
    binary: PathBuf,
    profile: PathBuf,
    version: &'static str,
    digest: String,
}

impl Profile {
    fn installed(engine: ChatEngine) -> Option<Self> {
        if engine == ChatEngine::Claude && !verified_flags(claude::process::FLAGS) {
            return None;
        }
        let home = dirs::home_dir()?;
        let (program, version, digest) = match engine {
            ChatEngine::Codex => (
                ".local/lib/node_modules/@openai/codex/node_modules/@openai/codex-linux-x64/vendor/x86_64-unknown-linux-musl/bin/codex",
                "codex-cli 0.180.0",
                "046cfe6da4cb02263537141873d63f8a7b457062aabc4a47d99a08c37ccec51b",
            ),
            ChatEngine::Claude => (
                ".local/bin/claude",
                "2.1.358 (Claude Code)",
                "b4867406bbf4053e627d466a46dde08b509962e4f0cd240deefc08ed440617d5",
            ),
        };
        Some(Self {
            engine,
            binary: home.join(program),
            profile: home.join(format!(".{}", engine.id())),
            version,
            digest: digest.to_owned(),
        })
    }

    fn verify(&self) -> bool {
        let Ok(mut file) = fs::File::open(&self.binary) else {
            return false;
        };
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.mode() & 0o022 == 0)
        {
            return false;
        }
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash).is_ok()
            && format!("{:x}", hash.finalize()) == self.digest
    }

    fn stage(&self, mode: &str) -> std::io::Result<(PathBuf, TempDir)> {
        let dir = tempfile::Builder::new()
            .prefix("tyller-engine-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()?;
        let root = dir.path();
        fs::create_dir(root.join("work"))?;
        let executable = |name: &str, bytes: &[u8]| -> std::io::Result<PathBuf> {
            let path = root.join(name);
            fs::write(&path, bytes)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
            Ok(path)
        };
        #[cfg(engine_guard)]
        executable(
            "guard",
            include_bytes!(concat!(env!("OUT_DIR"), "/engine-guard")),
        )?;
        executable("tyller-bridge", include_bytes!("relay.py"))?;
        let header = format!(
            "#!/usr/bin/python3 -I\nENGINE, BINARY, PROFILE, VERSION, MODE = {}\n",
            serde_json::to_string(&(
                self.engine.id(),
                self.binary.canonicalize()?,
                &self.profile,
                self.version,
                mode
            ))?
        );
        let path = executable(
            "supervisor",
            (header + include_str!("supervisor.py")).as_bytes(),
        )?;
        Ok((path, dir))
    }

    fn probe(&self) -> Option<Mode> {
        if !self.verify() {
            return None;
        }
        let (program, dir) = self.stage("probe").ok()?;
        let result = Command::new(program)
            .env_clear()
            .current_dir(dir.path().join("work"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .ok()?;
        match result.code()? {
            0 => Some(Mode::Confined),
            10 => Some(Mode::Cli),
            _ => None,
        }
    }
}

struct Provider(ChatEngine);
type Stamp = (u64, u64, i64, i64);
fn status(engine: ChatEngine) -> Option<Mode> {
    static CLAUDE: OnceLock<(Stamp, Option<Mode>)> = OnceLock::new();
    static CODEX: OnceLock<(Stamp, Option<Mode>)> = OnceLock::new();
    let cache = match engine {
        ChatEngine::Claude => &CLAUDE,
        ChatEngine::Codex if CODEX_VERIFIED => &CODEX,
        _ => return None,
    };
    let profile = Profile::installed(engine)?;
    let m = profile.binary.metadata().ok()?;
    let current = (m.dev(), m.ino(), m.ctime(), m.ctime_nsec());
    let (stamp, mode) = cache.get_or_init(|| (current, profile.probe()));
    (*stamp == current).then_some(*mode).flatten()
}

pub(super) fn cli_only(engine: ChatEngine) -> bool {
    status(engine) == Some(Mode::Cli)
}

impl codex::IsolatedLauncher for Provider {
    fn available(&self) -> bool {
        status(self.0).is_some()
    }
    fn prepare(&self, _: &TurnKey) -> Result<(PathBuf, TempDir), String> {
        let mode = status(self.0).ok_or(ERROR)?;
        let profile = Profile::installed(self.0)
            .filter(Profile::verify)
            .ok_or(ERROR)?;
        profile
            .stage(match mode {
                Mode::Confined => "confined",
                Mode::Cli => "cli",
            })
            .map_err(|_| ERROR.into())
    }
}
impl claude::Launcher for Provider {
    fn restore_private(&self, _: &TurnKey, _: &str) -> Result<bool, String> {
        Ok(false)
    }
}
pub(super) fn register() {
    claude::LAUNCHER.get_or_init(|| Box::new(Provider(ChatEngine::Claude)));
    if CODEX_VERIFIED {
        codex::LAUNCHER.get_or_init(|| Box::new(Provider(ChatEngine::Codex)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_claude_configuration_is_required() {
        let flags = claude::process::FLAGS;
        assert!(verified_flags(flags));
        for old in [
            "dontAsk",
            "none",
            "--strict-mcp-config",
            "--no-session-persistence",
            "--tools",
        ] {
            let mut altered = flags.to_vec();
            altered[flags.iter().position(|f| *f == old).unwrap()] = "changed";
            assert!(!verified_flags(&altered));
        }
        register();
        assert!(claude::LAUNCHER.get().is_some());
        assert!(codex::LAUNCHER.get().is_none());
    }

    #[test]
    fn changed_binary_cannot_even_run_version_probe() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("cli");
        fs::write(&binary, "#!/bin/sh\ntouch marker\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let mut profile = Profile::installed(ChatEngine::Claude).unwrap();
        profile.binary = binary;
        assert_eq!(profile.probe(), None);
    }
}

#[cfg(test)]
mod fallback;
