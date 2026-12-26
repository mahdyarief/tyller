//! "Does the shell have child processes?" without forking `pgrep`.
//!
//! The close-tab guard asks this on the main thread, so it must be a cheap
//! kernel query: `proc_listchildpids` on macOS, `/proc/<pid>/task/*/children`
//! on Linux (with a `/proc/*/stat` parent scan for kernels built without
//! `CONFIG_PROC_CHILDREN`), and the existing ToolHelp snapshot on Windows.

#[cfg(target_os = "macos")]
pub(super) fn shell_has_children(shell_pid: u32) -> bool {
    // One slot is enough: only existence matters, and the kernel fills what
    // fits and reports the count it wrote.
    let mut child: libc::pid_t = 0;
    let listed = unsafe {
        libc::proc_listchildpids(
            shell_pid as libc::pid_t,
            (&mut child as *mut libc::pid_t).cast(),
            std::mem::size_of::<libc::pid_t>() as libc::c_int,
        )
    };
    listed > 0
}

#[cfg(target_os = "linux")]
pub(super) fn shell_has_children(shell_pid: u32) -> bool {
    use std::fs;
    let tasks = format!("/proc/{shell_pid}/task");
    let mut readable = false;
    if let Ok(entries) = fs::read_dir(&tasks) {
        for task in entries.flatten() {
            match fs::read_to_string(task.path().join("children")) {
                Ok(children) => {
                    readable = true;
                    if children_listed(&children) {
                        return true;
                    }
                }
                Err(_) => continue,
            }
        }
    }
    if readable {
        return false;
    }
    // No `children` files (CONFIG_PROC_CHILDREN is off): scan parents.
    fs::read_dir("/proc").is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.bytes().all(|b| b.is_ascii_digit())
                    && fs::read_to_string(entry.path().join("stat"))
                        .ok()
                        .and_then(|stat| stat_parent(&stat))
                        == Some(shell_pid)
            })
        })
    })
}

/// A `children` file lists space-separated pids; empty means none.
#[cfg(any(target_os = "linux", test))]
fn children_listed(contents: &str) -> bool {
    contents.split_whitespace().next().is_some()
}

/// Parent pid from `/proc/<pid>/stat`: `pid (comm) state ppid ...` where
/// `comm` may itself contain spaces and parentheses, so anchor on the last `)`.
#[cfg(any(target_os = "linux", test))]
fn stat_parent(stat: &str) -> Option<u32> {
    let after = &stat[stat.rfind(')')? + 1..];
    after.split_whitespace().nth(1)?.parse().ok()
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
pub(super) fn shell_has_children(shell_pid: u32) -> bool {
    // pgrep -P exits 0 when shell_pid has at least one child, 1 when none.
    std::process::Command::new("pgrep")
        .args(["-P", &shell_pid.to_string()])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[cfg(windows)]
pub(super) fn shell_has_children(shell_pid: u32) -> bool {
    use std::mem::{size_of, zeroed};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32First, Process32Next, PROCESSENTRY32, TH32CS_SNAPPROCESS,
    };
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return false;
        }
        let mut entry: PROCESSENTRY32 = zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32>() as u32;
        let mut found = false;
        if Process32First(snapshot, &mut entry) != 0 {
            loop {
                if entry.th32ParentProcessID == shell_pid {
                    found = true;
                    break;
                }
                if Process32Next(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
        found
    }
}

/// The agent running in process group `group`: its leader, or a child a
/// wrapper started. One `ps` works on every Unix and is only run for a command
/// whose line names no agent.
#[cfg(unix)]
pub(super) fn group_agent(group: libc::pid_t) -> Option<String> {
    let output = std::process::Command::new("ps")
        .args(["-A", "-o", "pgid=", "-o", "args="])
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    agent_in_group(&String::from_utf8_lossy(&output.stdout), group)
}

/// Whether Freebuff runs under `shell_pid`, whatever started it.
#[cfg(unix)]
pub(super) fn runs_freebuff(shell_pid: u32) -> bool {
    std::process::Command::new("ps")
        .args(["-A", "-o", "pid=", "-o", "ppid=", "-o", "args="])
        .stderr(std::process::Stdio::null())
        .output()
        .is_ok_and(|output| freebuff_under(&String::from_utf8_lossy(&output.stdout), shell_pid))
}

// shortcut: Windows has no cheap look at command lines, so there only the
// command's own words count; add one if by-hand coordinators need it there.
#[cfg(windows)]
pub(super) fn runs_freebuff(_shell_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn freebuff_under(listing: &str, root: u32) -> bool {
    use crate::modules::agent_adapters::names_freebuff;
    let rows: Vec<(u32, u32, &str)> = listing
        .lines()
        .filter_map(|line| {
            let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
            let (parent, args) = rest.trim_start().split_once(char::is_whitespace)?;
            Some((pid.parse().ok()?, parent.parse().ok()?, args))
        })
        .collect();
    let mut family = vec![root];
    let mut at = 0;
    while let Some(&pid) = family.get(at) {
        at += 1;
        for &(child, parent, args) in &rows {
            if child == pid && names_freebuff(args) {
                return true;
            }
            if parent == pid && !family.contains(&child) {
                family.push(child);
            }
        }
    }
    false
}

#[cfg(unix)]
fn agent_in_group(listing: &str, group: libc::pid_t) -> Option<String> {
    use tyller_pty_core::agent_detect::{program_agent, registered_agents};
    let agents = registered_agents();
    let programs = || {
        listing.lines().filter_map(|line| {
            let mut words = line.split_whitespace();
            (words.next()?.parse() == Ok(group)).then_some(words)
        })
    };
    programs()
        .find_map(|words| program_agent(words, &agents))
        .or_else(|| {
            programs()
                .any(freebuff_script)
                .then(|| "freebuff".to_owned())
        })
}

/// A runner starts a script from Freebuff's own folder, such as
/// `node /opt/freebuff/index.js`. A script that carries the name itself was
/// already judged by its arguments.
#[cfg(unix)]
fn freebuff_script<'a>(mut words: impl Iterator<Item = &'a str>) -> bool {
    use crate::modules::agent_adapters::names_freebuff;
    use tyller_pty_core::agent_detect::{program_name, program_word};
    program_word(&mut words).is_some_and(|(word, runner)| {
        runner && names_freebuff(word) && !names_freebuff(&program_name(word))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn only_the_programs_of_the_foreground_group_name_an_agent() {
        let listing = "  7 codex\n 42 node /usr/bin/wrap.js codex\n 42 /opt/x/codex --model a\n\
                        50 vim codex\n 51 rg foo|codex\n 52 node --no-warnings /usr/bin/claude\n";
        assert_eq!(agent_in_group(listing, 42).as_deref(), Some("codex"));
        assert_eq!(agent_in_group(listing, 52).as_deref(), Some("claude"));
        for plain in [50, 51, 99] {
            assert_eq!(agent_in_group(listing, plain), None, "{plain}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn freebuff_behind_a_wrapper_names_its_group() {
        let listing = " 7 /bin/sh /opt/my-agent\n 7 node /opt/freebuff/index.js\n\
                        8 node /usr/bin/freebuff-auth run auto\n 9 /bin/sh /opt/my-agent\n\
                        9 /home/me/bin/freebuff\n 20 node /usr/bin/freebuff-auth list\n\
                        21 vim /src/freebuff/a.md\n 22 node /usr/bin/freebuff-auth monitor\n\
                        23 node build.js /src/freebuff\n";
        for group in [7, 8, 9] {
            assert_eq!(
                agent_in_group(listing, group).as_deref(),
                Some("freebuff"),
                "{group}"
            );
        }
        for group in [20, 21, 22, 23] {
            assert_eq!(agent_in_group(listing, group), None, "{group}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn freebuff_is_found_under_its_own_terminal_only() {
        let listing = "  7 1 -bash\n 8 7 /bin/sh /opt/my-agent\n 9 8 node /opt/freebuff/index.js\n\
                        20 1 -bash\n 21 20 vim notes\n 30 1 freebuff-auth run auto\n";
        for inside in [7, 8, 9, 30] {
            assert!(freebuff_under(listing, inside), "{inside}");
        }
        for outside in [20, 21, 99] {
            assert!(!freebuff_under(listing, outside), "{outside}");
        }
    }

    #[test]
    fn children_files_list_pids_or_nothing() {
        assert!(!children_listed(""));
        assert!(!children_listed("  \n"));
        assert!(children_listed("1234 "));
        assert!(children_listed("1 2 3\n"));
    }

    #[test]
    fn stat_parent_survives_awkward_command_names() {
        assert_eq!(stat_parent("42 (zsh) S 7 42 42 0 -1"), Some(7));
        assert_eq!(stat_parent("42 (a b) c) S 9 42"), Some(9));
        assert_eq!(stat_parent("42 (x) S"), None);
        assert_eq!(stat_parent("garbage"), None);
    }

    #[cfg(unix)]
    #[test]
    fn detects_real_children_without_forking_a_helper() {
        let me = std::process::id();
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn sleep");
        assert!(shell_has_children(me), "the sleeping child is visible");
        let _ = child.kill();
        let _ = child.wait();
        // A leaf process (the child itself) has none.
        let leaf = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .expect("spawn leaf");
        assert!(!shell_has_children(leaf.id()));
        let mut leaf = leaf;
        let _ = leaf.kill();
        let _ = leaf.wait();
    }

    #[cfg(unix)]
    #[test]
    fn a_missing_process_has_no_children() {
        // PID 0x7fff_fff0 is far above any real pid on supported systems.
        assert!(!shell_has_children(0x7fff_fff0));
    }
}
