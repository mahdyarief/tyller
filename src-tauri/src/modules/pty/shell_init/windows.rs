//! The shells this app offers on Windows. The core looks in more places (MSYS2,
//! Cygwin, Nushell, Scoop, a Git found through PATH), so its list and the check
//! against it are not used here.

use std::path::PathBuf;

use tyller_pty_core::shell_init::which_in_path;

use super::ShellInfo;

// Honor the override only if it matches an enumerated shell, so a tampered
// setting can't spawn an arbitrary binary across the IPC boundary.
pub fn sanitize_shell_override(shell: Option<String>) -> Option<String> {
    let candidate = shell
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let target = std::fs::canonicalize(&candidate).ok();
    let allowed = list_shells().into_iter().any(|s| {
        s.path == candidate || (target.is_some() && std::fs::canonicalize(&s.path).ok() == target)
    });
    if allowed {
        Some(candidate)
    } else {
        log::warn!("ignoring non-enumerated shell override '{candidate}'");
        None
    }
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
    if let Some(p) = which_in_path("pwsh.exe") {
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
    out
}

fn git_bash_path() -> Option<PathBuf> {
    // Git for Windows install locations only. A bash.exe on PATH is usually
    // the WSL launcher in System32, which is the separate WSL switcher.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_non_enumerated_override() {
        let exe = std::env::current_exe()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        assert_eq!(sanitize_shell_override(Some(exe)), None);
    }

    #[test]
    fn empty_or_missing_override_is_none() {
        assert_eq!(sanitize_shell_override(Some("   ".into())), None);
        assert_eq!(sanitize_shell_override(None), None);
    }
}
