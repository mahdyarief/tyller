use super::{ShellControlEnv, ShellInfo};
use tyller_workspace_core::env::WorkspaceEnv;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use portable_pty::CommandBuilder;

const PROFILE_PS1: &str = include_str!("../scripts/profile.ps1");

mod wsl;
use wsl::{build_wsl, normalize_script};

pub fn build(
    cwd: Option<String>,
    workspace: WorkspaceEnv,
    blocks: bool,
    shell: Option<String>,
    control: Option<ShellControlEnv>,
) -> Result<CommandBuilder, String> {
    if let WorkspaceEnv::Wsl { distro } = workspace {
        let _ = (blocks, shell, control);
        return build_wsl(cwd, distro);
    }
    let shell_path = shell
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .unwrap_or_else(super::windows_shell_path);
    let shell_name = shell_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let is_powershell = shell_name == "pwsh.exe" || shell_name == "powershell.exe";
    let is_bash = shell_name == "bash.exe";
    let is_cmd = shell_name == "cmd.exe";

    let mut cmd = CommandBuilder::new(&shell_path);
    super::apply_common(&mut cmd, cwd, blocks, control.as_ref());

    if is_cmd {
        let host = std::env::var("COMPUTERNAME").unwrap_or_default();
        let existing = std::env::var("PROMPT").ok();
        cmd.env("PROMPT", super::cmd_prompt(&host, existing.as_deref()));
    }

    if is_powershell {
        match prepare_ps_profile() {
            Ok(profile) => {
                cmd.arg("-NoLogo");
                cmd.arg("-NoExit");
                cmd.arg("-ExecutionPolicy");
                cmd.arg("Bypass");
                cmd.arg("-File");
                cmd.arg(profile);
            }
            Err(e) => {
                log::warn!("powershell shell integration disabled: {e}");
            }
        }
    } else if is_bash {
        // git-bash's /etc/profile cd's to $HOME unless CHERE_INVOKING is
        // set; keep the cwd we configured in apply_common.
        cmd.env("CHERE_INVOKING", "1");
        if let Some(msystem) = msys2_environment(&shell_path) {
            cmd.env("MSYSTEM", msystem);
        }
        // Native git-bash: same OSC 7/133 rcfile as Unix bash, in the
        // forward-slash form MSYS bash accepts.
        match prepare_bash_rcfile() {
            Ok(rc) => {
                cmd.arg("--rcfile");
                cmd.arg(rc.to_string_lossy().replace('\\', "/"));
                cmd.arg("-i");
            }
            Err(e) => {
                log::warn!("bash shell integration disabled: {e}");
            }
        }
    } else {
        log::info!("spawning {} without shell integration", shell_name);
    }

    log::info!("spawning Windows shell: {}", shell_path.display());
    Ok(cmd)
}

fn integration_root() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "could not resolve home dir".to_string())?;
    let root = home.join(".cache").join("tyller").join("shell-integration");
    fs::create_dir_all(&root).map_err(|e| format!("create {}: {e}", root.display()))?;
    Ok(root)
}

fn prepare_ps_profile() -> Result<PathBuf, String> {
    let dir = integration_root()?.join("powershell");
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let file = dir.join("profile.ps1");
    write_if_changed(&file, PROFILE_PS1)?;
    Ok(file)
}

fn prepare_bash_rcfile() -> Result<PathBuf, String> {
    let dir = integration_root()?.join("bash");
    fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let rc = dir.join("bashrc");
    write_if_changed(&rc, &normalize_script(super::bashrc_script()))?;
    Ok(rc)
}

pub fn list_shells() -> Vec<ShellInfo> {
    fn add(out: &mut Vec<ShellInfo>, name: &str, path: PathBuf, integrated: bool) {
        if path.is_file() {
            out.push(ShellInfo {
                name: name.to_string(),
                path: path.to_string_lossy().into_owned(),
                integrated,
            });
        }
    }

    let mut out = Vec::new();
    if let Some(p) = super::which_in_path("pwsh.exe") {
        add(&mut out, "PowerShell", p, true);
    } else if let Some(pf) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
        add(
            &mut out,
            "PowerShell",
            pf.join("PowerShell").join("7").join("pwsh.exe"),
            true,
        );
    }
    let system32 = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
        .join("System32");
    add(
        &mut out,
        "Windows PowerShell",
        system32
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe"),
        true,
    );
    add(&mut out, "Command Prompt", system32.join("cmd.exe"), false);
    if let Some(p) = git_bash_path() {
        add(&mut out, "Git Bash", p, true);
    }
    for root in msys2_roots() {
        add(
            &mut out,
            "MSYS2",
            root.join("usr").join("bin").join("bash.exe"),
            true,
        );
    }
    for root in cygwin_roots() {
        add(&mut out, "Cygwin", root.join("bin").join("bash.exe"), true);
    }
    if let Some(p) = super::which_in_path("nu.exe") {
        add(&mut out, "Nushell", p, false);
    }
    dedupe_shells(out)
}

/// One row per shell: a Git found both where it installs and through
/// PATH is the same file.
fn dedupe_shells(shells: Vec<ShellInfo>) -> Vec<ShellInfo> {
    let mut seen = Vec::new();
    shells
        .into_iter()
        .filter(|s| {
            let key = fs::canonicalize(&s.path)
                .unwrap_or_else(|_| PathBuf::from(s.path.to_ascii_lowercase()));
            if seen.contains(&key) {
                false
            } else {
                seen.push(key);
                true
            }
        })
        .collect()
}

fn env_dir(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).map(PathBuf::from)
}

/// Where Scoop keeps its apps: `%SCOOP%`, else `%USERPROFILE%\scoop`.
fn scoop_apps() -> Option<PathBuf> {
    env_dir("SCOOP")
        .or_else(|| env_dir("USERPROFILE").map(|home| home.join("scoop")))
        .map(|scoop| scoop.join("apps"))
}

/// A Git for Windows root holding `git.exe` somewhere below it: the
/// install has `bin\bash.exe` beside `cmd\git.exe` or `git-bash.exe`,
/// which the WSL launcher in System32 never has.
fn git_root_of(git_exe: &Path) -> Option<PathBuf> {
    git_exe.ancestors().skip(1).take(3).find_map(|dir| {
        let bash = dir.join("bin").join("bash.exe");
        let git =
            dir.join("cmd").join("git.exe").is_file() || dir.join("git-bash.exe").is_file();
        (bash.is_file() && git).then(|| dir.to_path_buf())
    })
}

/// An MSYS2 install root (`msys2.exe` beside `usr\bin\bash.exe`).
fn is_msys2_root(root: &Path) -> bool {
    root.join("msys2.exe").is_file() && root.join("usr").join("bin").join("bash.exe").is_file()
}

fn msys2_roots() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(drive) = std::env::var_os("SystemDrive") {
        // "C:" names a drive, not its root: join would give "C:msys64".
        let mut root = drive;
        root.push(r"\msys64");
        candidates.push(PathBuf::from(root));
    }
    candidates.push(PathBuf::from(r"C:\msys64"));
    if let Some(apps) = scoop_apps() {
        candidates.push(apps.join("msys2").join("current"));
    }
    let mut roots: Vec<PathBuf> = Vec::new();
    for root in candidates {
        if is_msys2_root(&root) && !roots.contains(&root) {
            roots.push(root);
        }
    }
    roots.truncate(1);
    roots
}

fn cygwin_roots() -> Vec<PathBuf> {
    [r"C:\cygwin64", r"C:\cygwin"]
        .into_iter()
        .map(PathBuf::from)
        .filter(|root| root.join("bin").join("bash.exe").is_file())
        .take(1)
        .collect()
}

/// MSYS2's bash picks its environment from `MSYSTEM`; without one its
/// profile starts the bare MSYS one, so a terminal gets MSYS2's default
/// (UCRT64) unless the user set their own.
fn msys2_environment(shell_path: &Path) -> Option<&'static str> {
    let root = shell_path.parent()?.parent()?.parent()?;
    (is_msys2_root(root) && std::env::var_os("MSYSTEM").is_none()).then_some("UCRT64")
}

fn git_bash_path() -> Option<PathBuf> {
    // Git for Windows installs only. A bash.exe on PATH is usually the WSL
    // launcher in System32, which is the separate WSL switcher; a Git
    // elsewhere (Scoop, a custom folder) is found from its git.exe.
    if let Some(apps) = scoop_apps() {
        let bash = apps
            .join("git")
            .join("current")
            .join("bin")
            .join("bash.exe");
        if bash.is_file() {
            return Some(bash);
        }
    }
    if let Some(root) = super::which_in_path("git.exe").and_then(|git| git_root_of(&git)) {
        return Some(root.join("bin").join("bash.exe"));
    }
    for var in ["ProgramFiles", "ProgramFiles(x86)", "LocalAppData"] {
        if let Some(base) = std::env::var_os(var).map(PathBuf::from) {
            for rel in [
                r"Git\bin\bash.exe",
                r"Git\usr\bin\bash.exe",
                r"Programs\Git\bin\bash.exe",
            ] {
                let candidate = base.join(rel);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    None
}

fn write_if_changed(path: &Path, content: &str) -> Result<(), String> {
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == content {
            return Ok(());
        }
    }
    let mut tmp: OsString = path.as_os_str().to_owned();
    tmp.push(".__tyller_tmp__");
    let tmp = PathBuf::from(tmp);
    fs::write(&tmp, content).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename {} -> {}: {e}", tmp.display(), path.display())
    })
}

#[cfg(test)]
mod tests;
