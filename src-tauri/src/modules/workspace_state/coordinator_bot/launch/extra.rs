//! Only these engines can use the additional read-only mounts. There is no
//! CLI-only mode, PATH search or host package manager in this launcher.
use super::super::ChatReason;
use super::*;
use std::{
    io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

mod package;
pub(in super::super) mod provider;

pub(in super::super) fn shutdown() {
    package::clear()
}

// Both scripts together build this sandbox.
fn audited() -> bool {
    cfg!(engine_guard)
        && verified_supervisor(include_bytes!("supervisor.py"))
        && format!("{:x}", Sha256::digest(include_bytes!("extra.py")))
            == "a940ce8b4aa41d924c793d9008d02d3d6e29dc372b1a7574da9c0bd8b6da510c"
}

pub(in super::super) static OPENCLAUDE: Spec = Spec {
    program: ".nvm/versions/node/v24.24.0/bin/node",
    version: "0.39.3-by-rayss (OpenClaude)",
    digest: "a1fe8ecc240253eb4169f5ae12b3a46a422d78a3fb236fe3dc1dbd9cedf152c0",
    sandbox: &sandbox::OPENCLAUDE,
    reviewed: "d35e8fab55c805d0c5e391d686b5e11e6d6bb8f459d4811293bad3644696ed9a",
    mounts: Some(&OPEN),
    audit: audited,
    cache: OnceLock::new(),
};

pub(in super::super) static KILO: Spec = Spec {
    program: ".local/lib/node_modules/@kilocode/cli/node_modules/@kilocode/cli-linux-x64/bin/kilo",
    version: "7.11.3",
    digest: "23e078201700e502e50d4662fcdb56ffb495dd0b6a378d8db561573542cdad0b",
    sandbox: &sandbox::KILO,
    reviewed: "70b1075826ac6236cb40f3274621c5b894b0e9910963e2858d7c9bee6f04f5b1",
    mounts: Some(&KILO_MOUNTS),
    audit: audited,
    cache: OnceLock::new(),
};
static KILO_MOUNTS: Mounts = Mounts {
    package: None,
    login: None,
    unified: None,
    route: None,
    copied: true,
    packed: false,
    changed: AtomicBool::new(false),
};
pub(in super::super) static ANTIGRAVITY: Spec = Spec {
    program: ".local/bin/agy",
    version: "1.6.5",
    digest: "effda63696d55f797d5035dcbb36337b02d74ac627c1d01ea2919feef2007056",
    sandbox: &sandbox::ANTIGRAVITY,
    reviewed: "de9d3c3e24f94cb055c1f091f5c7e4d9351fed9b85ef350ce57f8e59d12af55a",
    mounts: Some(&ANTIGRAVITY_MOUNTS),
    audit: audited,
    cache: OnceLock::new(),
};
static ANTIGRAVITY_MOUNTS: Mounts = Mounts {
    package: None,
    login: Some(".gemini/antigravity-cli/antigravity-oauth-token"),
    unified: Some((
        ".gemini/antigravity-cli/antigravity-oauth-token-unified-session",
        ".gemini/antigravity-cli/antigravity-oauth-token-unified",
    )),
    route: None,
    copied: false,
    packed: false,
    changed: AtomicBool::new(false),
};
pub(in super::super) static COMMANDCODE: Spec = Spec {
    program: "/usr/bin/node",
    version: "1.100.3",
    digest: "d6e3b49e52c457fad95969f71c002e87f39c354647a9648cedf43f99eca555c4",
    sandbox: &sandbox::COMMANDCODE,
    reviewed: "d3500db4e40b10e1a572cd3be63ae11e444518fdeb9c855c7b164359d747e571",
    mounts: Some(&COMMANDCODE_MOUNTS),
    audit: audited,
    cache: OnceLock::new(),
};
static COMMANDCODE_MOUNTS: Mounts = Mounts {
    package: Some(".local/lib/node_modules/command-code"),
    login: Some(".commandcode/auth.json"),
    unified: None,
    route: None,
    copied: false,
    packed: false,
    changed: AtomicBool::new(false),
};
type Chosen = fn(&Path) -> Result<bool, ()>;

pub(super) struct Mounts {
    package: Option<&'static str>,
    login: Option<&'static str>,
    /// While the first file exists, the CLI uses the second one as its login.
    unified: Option<(&'static str, &'static str)>,
    /// Whether its owner chose another provider, which needs no login file.
    route: Option<Chosen>,
    /// Its program is group-writable: only a verified private copy runs.
    pub(super) copied: bool,
    /// The same for its package.
    packed: bool,
    changed: AtomicBool,
}
static OPEN: Mounts = Mounts {
    package: Some(".local/lib/node_modules/@rayss-dev/openclaude"),
    login: Some(".openclaude/.credentials.json"),
    unified: None,
    route: Some(|home| provider::summary(home).map(|chosen| chosen.is_some())),
    copied: false,
    packed: true,
    changed: AtomicBool::new(false),
};

pub(super) fn mounts(engine: ChatEngine) -> Option<&'static Mounts> {
    engine.entry()?.profile?.mounts
}

// npm installs this executable group-writable. Only a verified private
// snapshot is ever mounted into the sandbox, even for a version probe.
pub(super) fn private_binary(p: &Profile, root: &Path) -> io::Result<PathBuf> {
    let path = root.join("program");
    fs::copy(&p.binary, &path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o500))?;
    if !Profile::matches(&path, &p.digest) {
        if let Some(m) = p.spec.mounts {
            m.mark_changed()
        }
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(path)
}

impl Mounts {
    /// The login, and the marker that selects it.
    fn selected_login(&self, home: &Path) -> (Option<&'static str>, Option<&'static str>) {
        match self.unified {
            Some((marker, login)) if home.join(marker).is_file() => (Some(login), Some(marker)),
            _ => (self.login, None),
        }
    }
    fn login_ok(&self, home: &Path) -> bool {
        match self.route.map(|route| route(home)) {
            Some(Ok(true)) => return true,
            Some(Err(())) => return false,
            _ => {}
        }
        self.selected_login(home).0.is_none_or(|login| {
            let path = home.join(login);
            path.symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.nlink() == 1)
                && path.canonicalize().is_ok_and(|p| p == path)
        })
    }
    pub(super) fn ready(&self, home: &Path) -> bool {
        !self.changed.load(Ordering::Relaxed) && self.login_ok(home)
    }
    pub(super) fn mark_changed(&self) {
        self.changed.store(true, Ordering::Relaxed);
    }
    pub(super) fn verify(&self, p: &Profile) -> bool {
        // A packed one is verified on the private copy inside stage().
        let ok = match self.package {
            Some(path) if self.packed => {
                let package = p.profile.join(path);
                package.canonicalize().is_ok_and(|path| path == package)
                    && package.is_dir()
                    && p.binary.canonicalize().is_ok_and(|path| path == p.binary)
                    && p.binary
                        .metadata()
                        .is_ok_and(|m| m.is_file() && m.mode() & 0o022 == 0)
            }
            Some(pkg) => {
                fingerprint(&p.binary, &p.profile.join(pkg)).is_ok_and(|hash| hash == p.digest)
            }
            None if self.copied => {
                p.binary
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
                    && p.binary.canonicalize().is_ok_and(|path| path == p.binary)
            }
            None => Profile::matches(&p.binary, &p.digest),
        };
        if !ok {
            self.mark_changed()
        }
        ok
    }
    pub(super) fn script(&self, profile: &Profile) -> io::Result<String> {
        let home = &profile.profile;
        let mut package = self.package.map(|p| home.join(p)).unwrap_or_default();
        if self.packed {
            package = package::get(profile, &package).inspect_err(|_| self.mark_changed())?;
        }
        let base = include_str!("supervisor.py");
        let (prefix, rest) = base.split_once("def command(").unwrap();
        let (_, main) = rest.split_once("def main():").unwrap();
        let (login, marker) = self.selected_login(home);
        let config = serde_json::to_string(&(
            package,
            login.unwrap_or_default(),
            marker.unwrap_or_default(),
        ))?;
        Ok(format!(
            "{prefix}\nPACKAGE, LOGIN, MARKER = {config}\n{}\ndef main():{main}",
            include_str!("extra.py")
        ))
    }
}

pub(in super::super) fn reason(engine: ChatEngine) -> ChatReason {
    if engine
        .entry()
        .and_then(|e| e.profile)
        .and_then(|s| s.cache.get())
        .is_some_and(|probe| probe.changed.load(Ordering::Relaxed))
    {
        return ChatReason::InstallChanged;
    }
    if let Some(m) = mounts(engine) {
        if m.changed.load(Ordering::Relaxed) {
            return ChatReason::InstallChanged;
        }
        if let Some(profile) = Profile::installed(engine) {
            let route = engine.entry().and_then(|e| e.route);
            if route.is_some_and(|r| (r.model)().is_err()) {
                return ChatReason::SettingsUnavailable;
            }
            if profile.binary.is_file() && !m.login_ok(&profile.profile) {
                return ChatReason::LoginRequired;
            }
        }
    }
    ChatReason::LauncherUnavailable
}

pub(in super::super) fn available(engine: ChatEngine) -> bool {
    status(engine).is_some()
}

// npm installed this tree group-writable. Copy only ordinary entries,
// then hash the exact private tree mounted by the supervisor.
fn snapshot(src: &Path, dst: &Path) -> io::Result<()> {
    fs::create_dir(dst)?;
    fs::set_permissions(dst, fs::Permissions::from_mode(0o700))?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            snapshot(&entry.path(), &target)?;
        } else if kind.is_file() {
            use std::os::unix::fs::OpenOptionsExt;
            let mut source = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(entry.path())?;
            if !source.metadata()?.is_file() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            io::copy(&mut source, &mut fs::File::create_new(&target)?)?;
            fs::set_permissions(target, fs::Permissions::from_mode(0o600))?;
        } else {
            return Err(io::ErrorKind::InvalidData.into());
        }
    }
    Ok(())
}

// Prefix-free encoding. Directory names are sorted by raw bytes. Internal
// links hash their targets as names, not a second traversal of the subtree.
fn fingerprint(node: &Path, package: &Path) -> io::Result<String> {
    use std::os::unix::fs::OpenOptionsExt;
    fn walk(path: &Path, base: &Path, h: &mut Sha256) -> io::Result<()> {
        let meta = path.symlink_metadata()?;
        if meta.is_symlink() {
            let target = path.read_link()?;
            if target.is_absolute() || !path.canonicalize()?.starts_with(base) {
                return Err(io::ErrorKind::InvalidData.into());
            }
            h.update(b"L");
            h.update(target.as_os_str().as_encoded_bytes());
            h.update([0]);
        } else if meta.mode() & 0o022 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        } else if meta.is_dir() {
            h.update(b"D");
            let mut children = fs::read_dir(path)?
                .map(|e| e.map(|x| x.file_name()))
                .collect::<io::Result<Vec<_>>>()?;
            children.sort();
            for name in children {
                h.update(name.as_encoded_bytes());
                h.update([0]);
                walk(&path.join(name), base, h)?;
            }
            h.update([0]);
        } else if meta.is_file() {
            h.update(b"F");
            h.update(meta.len().to_le_bytes());
            let mut file = fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)?;
            io::copy(&mut file, h)?;
        } else {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(())
    }
    if node.canonicalize()? != node
        || !node.symlink_metadata()?.is_file()
        || node.metadata()?.mode() & 0o111 == 0
        || package.canonicalize()? != package
        || !package.is_dir()
    {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut hash = Sha256::new();
    walk(node, package, &mut hash)?;
    walk(package, package, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests;
