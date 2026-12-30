//! Native Linux launch profiles. Only the audited builds can be selected.
//! CLI paths, flags, relay and supervisor are never taken from Space settings.
use super::{claude, codex, ChatEngine, TurnKey};
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::PathBuf,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
};
use tempfile::TempDir;

pub(super) mod extra;
mod sandbox;
use sandbox::Sandbox;
const ERROR: &str = "engine_unavailable";
// Audit the launch flags together with the pinned code-mode helper.
fn verified_supervisor(script: &[u8]) -> bool {
    format!("{:x}", Sha256::digest(script))
        == "f0ad61865942dffbba00259bb2eec53e8490a955b79ae02a2e4eb281cae789cc"
}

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

pub(super) struct Spec {
    program: &'static str,
    version: &'static str,
    digest: &'static str,
    sandbox: &'static Sandbox,
    /// The digest of `sandbox` as it was reviewed.
    reviewed: &'static str,
    mounts: Option<&'static extra::Mounts>,
    audit: fn() -> bool,
    cache: OnceLock<Probe>,
}

pub(super) static CODEX: Spec = Spec {
    program: ".local/lib/node_modules/@openai/codex/node_modules/@openai/codex-linux-x64/vendor/x86_64-unknown-linux-musl/bin/codex",
    version: "codex-cli 0.180.0",
    digest: "046cfe6da4cb02263537141873d63f8a7b457062aabc4a47d99a08c37ccec51b",
    sandbox: &sandbox::CODEX,
    reviewed: "f218c3dbb0bce9cef3c390730daf31b77f5dae67e7b7b64de10040258f3efaa6",
    mounts: None,
    audit: || verified_supervisor(include_bytes!("supervisor.py")),
    cache: OnceLock::new(),
};
pub(super) static CLAUDE: Spec = Spec {
    program: ".local/bin/claude",
    version: "2.1.358 (Claude Code)",
    digest: "b4867406bbf4053e627d466a46dde08b509962e4f0cd240deefc08ed440617d5",
    sandbox: &sandbox::CLAUDE,
    reviewed: "a761521110f3e74997b47ce50987ade5db4a17dec95a5791dc2bf398b198cb70",
    mounts: None,
    audit: || verified_flags(claude::process::FLAGS),
    cache: OnceLock::new(),
};

pub(super) static OPENCODE: Spec = Spec {
    program: ".local/bin/opencode",
    version: "opencode v2.6.7",
    digest: "e92f7128630d206bd32ae5a8e9adfed106b1c97082ffdc591e742ae6a396d34f",
    sandbox: &sandbox::OPENCODE,
    reviewed: "731709b307deda7dd0c0bd4750fee35e270b05a1cef9cf54817666e85af52444",
    mounts: None,
    audit: || cfg!(engine_guard) && verified_supervisor(include_bytes!("supervisor.py")),
    cache: OnceLock::new(),
};

pub(super) fn acp(engine: ChatEngine) -> impl codex::IsolatedLauncher {
    Provider(engine)
}

struct Profile {
    engine: ChatEngine,
    spec: &'static Spec,
    binary: PathBuf,
    profile: PathBuf,
    version: &'static str,
    digest: String,
    helper_digest: String,
}

// Prefer the audited native install, including when a service has no login PATH.
// Never execute a JS wrapper or start a login shell under the writer lock.
fn resolve(engine: ChatEngine, native: PathBuf) -> PathBuf {
    use crate::modules::lsp;
    if native.exists() {
        return native;
    }
    let Some(path) =
        lsp::resolve_binary_in(engine.id(), lsp::cached_path()).and_then(|p| p.canonicalize().ok())
    else {
        return native;
    };
    if path.ends_with("bin/codex.js") {
        if let Some(package) = path.parent().and_then(std::path::Path::parent) {
            return package.join(
                "node_modules/@openai/codex-linux-x64/vendor/x86_64-unknown-linux-musl/bin/codex",
            );
        }
    }
    path
}

impl Profile {
    fn installed(engine: ChatEngine) -> Option<Self> {
        let spec = engine.entry()?.profile?;
        if !(spec.audit)() || !spec.sandbox.matches(spec.reviewed) {
            return None;
        }
        let home = dirs::home_dir()?;
        Some(Self {
            engine,
            spec,
            binary: if spec.mounts.is_some() {
                home.join(spec.program)
            } else {
                resolve(engine, home.join(spec.program))
            },
            profile: if spec.mounts.is_some() {
                home
            } else {
                home.join(format!(".{}", engine.id()))
            },
            version: spec.version,
            digest: spec.digest.to_owned(),
            helper_digest: spec
                .sandbox
                .helper
                .as_ref()
                .map_or_else(String::new, |helper| helper.digest.to_owned()),
        })
    }

    fn verify(&self) -> bool {
        if let Some(m) = self.spec.mounts {
            return m.verify(self);
        }
        if let Some(helper) = &self.spec.sandbox.helper {
            let Ok(binary) = self.binary.canonicalize() else {
                return false;
            };
            if !Self::matches(&binary.with_file_name(helper.name), &self.helper_digest) {
                return false;
            }
        }
        Self::matches(&self.binary, &self.digest)
    }

    fn matches(path: &std::path::Path, digest: &str) -> bool {
        let Ok(mut file) = fs::File::open(path) else {
            return false;
        };
        if !file
            .metadata()
            .is_ok_and(|m| m.is_file() && m.mode() & 0o022 == 0 && m.mode() & 0o111 != 0)
        {
            return false;
        }
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash).is_ok() && format!("{:x}", hash.finalize()) == digest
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
            "#!/usr/bin/python3 -I\nENGINE, BINARY, PROFILE, VERSION, MODE, SANDBOX = {}\n",
            serde_json::to_string(&(
                self.engine.id(),
                if self.spec.mounts.is_some_and(|m| m.copied) {
                    extra::private_binary(self, root)?
                } else {
                    self.binary.canonicalize()?
                },
                &self.profile,
                self.version,
                mode,
                self.spec.sandbox.json()
            ))?
        );
        let path = executable(
            "supervisor",
            (header
                + &match self.spec.mounts {
                    Some(m) => m.script(self)?,
                    None => include_str!("supervisor.py").into(),
                })
                .as_bytes(),
        )?;
        Ok((path, dir))
    }

    #[cfg(test)]
    fn probe(&self) -> Option<Mode> {
        self.verify().then(|| self.probe_verified()).flatten()
    }

    fn probe_verified(&self) -> Option<Mode> {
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
            10 if self.spec.sandbox.bare => Some(Mode::Cli),
            _ => None,
        }
    }
}

pub(super) struct Provider(ChatEngine);
type FileStamp = (u64, u64, i64, i64);
type Stamp = (FileStamp, Option<FileStamp>);
struct Probe {
    stamp: Stamp,
    mode: Option<Mode>,
    changed: AtomicBool,
}

impl Probe {
    fn check(profile: &Profile, stamp: Stamp) -> Self {
        let verified = profile.verify();
        Self {
            stamp,
            mode: verified.then(|| profile.probe_verified()).flatten(),
            changed: AtomicBool::new(!verified),
        }
    }

    fn mode_for(&self, stamp: Stamp) -> Option<Mode> {
        if self.stamp != stamp {
            self.changed.store(true, Ordering::Relaxed);
            return None;
        }
        if self.changed.load(Ordering::Relaxed) {
            return None;
        }
        self.mode
    }
}

fn file_stamp(path: &std::path::Path) -> Option<FileStamp> {
    let m = path.metadata().ok()?;
    Some((m.dev(), m.ino(), m.ctime(), m.ctime_nsec()))
}
fn status(engine: ChatEngine) -> Option<(Profile, Mode)> {
    let spec = engine.entry()?.profile?;
    let cache = &spec.cache;
    crate::modules::lsp::resolve_binary_in("/usr/bin/python3", None)?;
    let profile = Profile::installed(engine)?;
    if let Some(m) = spec.mounts {
        if !m.ready(&profile.profile) {
            return None;
        }
    }
    let binary = profile.binary.canonicalize().ok()?;
    let helper = match &spec.sandbox.helper {
        Some(helper) => Some(file_stamp(&binary.with_file_name(helper.name))?),
        None => None,
    };
    let current = (file_stamp(&binary)?, helper);
    let mode = cache
        .get_or_init(|| Probe::check(&profile, current))
        .mode_for(current)?;
    if mode == Mode::Confined {
        crate::modules::lsp::resolve_binary_in("/usr/bin/bwrap", None)?;
    }
    Some((profile, mode))
}

// The stamp and exact version are rechecked even on a cache hit.
pub(super) fn model_key(engine: ChatEngine) -> Option<(PathBuf, &'static str)> {
    let (profile, _) = status(engine)?;
    Some((profile.binary.canonicalize().ok()?, profile.version))
}

pub(super) fn discover(engine: ChatEngine) -> Result<Vec<super::ChatModel>, String> {
    discover_selected(engine, None)
}
pub(super) fn discover_selected(
    engine: ChatEngine,
    model: Option<&str>,
) -> Result<Vec<super::ChatModel>, String> {
    let (profile, mode) = status(engine).ok_or(ERROR)?;
    if !profile.verify() {
        return Err(ERROR.into());
    }
    let (program, dir) = profile
        .stage(match mode {
            Mode::Confined => "confined",
            Mode::Cli => "cli",
        })
        .map_err(|_| ERROR)?;
    let mut cmd = Command::new(program);
    cmd.current_dir(dir.path().join("work")).env_clear();
    (engine.entry().ok_or(ERROR)?.discover)(engine, cmd, model.map(str::to_string), false)
}

pub(super) fn cli_only(engine: ChatEngine) -> bool {
    matches!(status(engine), Some((_, Mode::Cli)))
}

impl codex::IsolatedLauncher for Provider {
    fn available(&self) -> bool {
        status(self.0).is_some()
    }
    fn prepare(&self, _: &TurnKey) -> Result<(PathBuf, TempDir), String> {
        let (profile, mode) = status(self.0).ok_or(ERROR)?;
        if !profile.verify() {
            return Err(ERROR.into());
        }
        profile
            .stage(match mode {
                Mode::Confined => "confined",
                Mode::Cli => "cli",
            })
            .map_err(|_| "engine_stage_failed".into())
    }
}
impl claude::Launcher for Provider {
    fn restore_private(&self, _: &TurnKey, _: &str) -> Result<bool, String> {
        Ok(false)
    }
}
pub(super) fn register() {
    for entry in super::registry::entries() {
        if let Some(register) = entry.launcher {
            register(Provider(entry.id));
        }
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
    }

    #[test]
    fn codex_requires_the_tested_configuration_and_companion() {
        register();
        assert!(codex::LAUNCHER.get().is_some());
        let script = include_str!("supervisor.py");
        assert!(verified_supervisor(script.as_bytes()));
        assert!(!verified_supervisor(
            script.replace("--ro-bind", "--bind").as_bytes()
        ));
        assert!(CODEX.sandbox.matches(CODEX.reviewed));
        assert!(!CLAUDE.sandbox.matches(CODEX.reviewed));
        assert!(CODEX
            .sandbox
            .json()
            .contains(r#"sandbox_mode=\"read-only\""#));
        let dir = tempfile::tempdir().unwrap();
        let mut profile = Profile::installed(ChatEngine::Codex).unwrap();
        profile.binary = dir.path().join("codex");
        fs::write(&profile.binary, b"fake").unwrap();
        fs::set_permissions(&profile.binary, fs::Permissions::from_mode(0o700)).unwrap();
        profile.digest = format!("{:x}", Sha256::digest(b"fake"));
        assert!(!profile.verify());
        fs::copy(&profile.binary, dir.path().join("codex-code-mode-host")).unwrap();
        assert!(!profile.verify());
    }

    #[test]
    fn changed_binary_cannot_even_run_version_probe() {
        let dir = tempfile::tempdir().unwrap();
        let binary = dir.path().join("cli");
        fs::write(&binary, "#!/bin/sh\ntouch marker\n").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
        let mut profile = Profile::installed(ChatEngine::Claude).unwrap();
        profile.binary = binary;
        let stamp = (file_stamp(&profile.binary).unwrap(), None);
        let probe = Probe::check(&profile, stamp);
        assert_eq!(probe.mode_for(stamp), None);
        assert!(probe.changed.load(Ordering::Relaxed));
        let valid = Probe {
            stamp,
            mode: Some(Mode::Cli),
            changed: AtomicBool::new(false),
        };
        assert_eq!(valid.mode_for(stamp), Some(Mode::Cli));
        assert_eq!(valid.mode_for((stamp.0, Some(stamp.0))), None);
        assert!(valid.changed.load(Ordering::Relaxed));
    }
}

#[cfg(test)]
mod fallback;

#[cfg(test)]
mod live;

#[cfg(test)]
mod opencode_tests {
    use super::*;

    #[test]
    fn opencode_requires_pinned_native_binary_and_private_procfs() {
        if !cfg!(engine_guard) {
            assert!(!(OPENCODE.audit)());
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut profile = Profile::installed(ChatEngine::OpenCode).unwrap();
        profile.binary = dir.path().join("missing");
        assert_eq!(profile.probe(), None);
        fs::write(&profile.binary, b"#!/bin/sh\necho 'opencode v2.6.7'\n").unwrap();
        fs::set_permissions(&profile.binary, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(profile.probe(), None);
        profile.digest = format!("{:x}", Sha256::digest(fs::read(&profile.binary).unwrap()));
        // No /bin/sh inside the namespace. Falling back to host execution would succeed.
        assert_eq!(profile.probe(), None);
        let (program, root) = profile.stage("cli").unwrap();
        let result = Command::new(program)
            .env_clear()
            .arg("acp")
            .current_dir(root.path().join("work"))
            .status()
            .unwrap();
        assert!(!result.success());
    }
}
