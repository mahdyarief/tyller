use super::*;
use std::{
    fs as disk,
    io::{self, Read},
    os::unix::{io::AsRawFd, process::CommandExt},
    process::{Child, Command, Stdio},
    thread,
};
use tempfile::TempDir;

impl Recipe {
    pub(super) fn validate(&self) -> Result<(), String> {
        if self.name.is_empty()
            || self.name.len() > 64
            || !self
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
            || !matches!(
                self.program.as_str(),
                "/usr/bin/make"
                    | "/usr/bin/cmake"
                    | "/usr/bin/ninja"
                    | "/usr/bin/ctest"
                    | "/usr/bin/pytest"
                    | "/usr/bin/eslint"
                    | "/usr/bin/cargo"
                    | "/usr/bin/npm"
            )
            || !(1..=60).contains(&self.seconds)
            || self.args.len() > 16
            || self.args.iter().any(|a| {
                a.is_empty()
                    || a.len() > 128
                    || !a
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b))
            })
        {
            return Err(DENY.into());
        }
        Ok(())
    }
}

// Copy through pinned fds. No bind mount of the host project or home, no
// symlinks, hidden files, special files, hardlinks or protected paths.
pub(super) fn snapshot(target: &Target) -> Result<TempDir, String> {
    use std::os::unix::fs::PermissionsExt;
    let copy = tempfile::Builder::new()
        .permissions(disk::Permissions::from_mode(0o700))
        .tempdir()
        .map_err(|_| DENY)?;
    if copy.path().starts_with(&target.path) {
        return Err(DENY.into());
    }
    let mut stack = vec![(target.clone(), copy.path().to_owned())];
    let mut left = 32 * 1024 * 1024u64;
    let mut count = 0;
    let deadline = Instant::now() + Duration::from_secs(5);
    while let Some((dir, out)) = stack.pop() {
        let fd = dir.checked(libc::O_RDONLY | libc::O_DIRECTORY)?;
        for entry in
            disk::read_dir(format!("/proc/self/fd/{}", fd.as_raw_fd())).map_err(|_| DENY)?
        {
            count += 1;
            if count > 4096 || Instant::now() >= deadline {
                return Err("recipe copy limit".into());
            }
            let name = entry.map_err(|_| DENY)?.file_name();
            let name = name.to_str().ok_or(DENY)?;
            if name.starts_with('.') || matches!(name, "target" | "node_modules") {
                continue;
            }
            let Ok(child) = Target::new(dir.path.to_str().ok_or(DENY)?, name) else {
                continue;
            };
            let dest = out.join(name);
            if child.dir {
                disk::create_dir(&dest).map_err(|_| DENY)?;
                stack.push((child, dest));
            } else {
                let mut src = child.checked(libc::O_RDONLY)?.take(left + 1);
                let mut file = disk::File::create_new(dest).map_err(|_| DENY)?;
                let n = io::copy(&mut src, &mut file).map_err(|_| DENY)?;
                left = left.checked_sub(n).ok_or("recipe copy limit")?;
            }
        }
    }
    Ok(copy)
}

pub(super) struct Running {
    child: Child,
    _copy: TempDir,
    deadline: Instant,
}
const BWRAP: &str = "/usr/bin/bwrap";
const ISOLATION: &str = "Bubblewrap could not create the required isolated environment.";

pub(in super::super) fn probe() -> Result<(), &'static str> {
    probe_with(BWRAP)
}

// Exercise the actual launch profile, including the namespace setup, mounts,
// rlimits and tmpfs size option. Never retry with fewer restrictions.
fn probe_with(helper: &str) -> Result<(), &'static str> {
    let empty = tempfile::tempdir().map_err(|_| "Cannot create a private temporary directory.")?;
    let root = empty.path().to_str().ok_or(ISOLATION)?;
    Target::new(root, ".")
        .and_then(|t| t.checked(libc::O_RDONLY | libc::O_DIRECTORY))
        .map_err(|_| "Linux file descriptor checks are unavailable.")?;
    let probe = spawn(helper, "/usr/bin/true", &[], 4, empty)
        .map_err(|_| "Bubblewrap is missing or cannot start.")?;
    let (success, output) = probe.finish(|| true).map_err(|_| ISOLATION)?;
    if success {
        Ok(())
    } else if output.contains("Unknown option --size") {
        Err("Bubblewrap lacks the required --size option.")
    } else if output.contains("RTM_NEWADDR") {
        Err("The host blocked Bubblewrap network namespace setup.")
    } else {
        Err(ISOLATION)
    }
}

pub(super) fn launch(r: &Recipe, copy: TempDir) -> Result<Running, String> {
    capability().map_err(|_| UNAVAILABLE)?;
    r.validate()?;
    spawn(BWRAP, &r.program, &r.args, r.seconds, copy)
}
fn spawn(
    helper: &str,
    program: &str,
    args: &[String],
    seconds: u32,
    copy: TempDir,
) -> Result<Running, String> {
    let mut cmd = Command::new(helper);
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .current_dir("/")
        .args([
            "--unshare-all",
            "--new-session",
            "--unshare-user",
            "--unshare-pid",
            "--unshare-net",
            "--die-with-parent",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr/bin",
            "/usr/bin",
            "--ro-bind",
            "/usr/lib",
            "/usr/lib",
            "--ro-bind",
            "/usr/lib64",
            "/usr/lib64",
            "--symlink",
            "usr/bin",
            "bin",
            "--symlink",
            "usr/lib",
            "lib",
            "--symlink",
            "usr/lib64",
            "lib64",
            "--dev",
            "/dev",
            "--size",
            "67108864",
            "--tmpfs",
            "/tmp",
            "--ro-bind",
        ])
        .arg(copy.path())
        .args(["/project", "--chdir", "/project", "--"])
        .arg(program)
        .args(args)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Per-process ceilings supplement the wall clock timeout and bounded pipes.
    // SAFETY: the child only sets numeric limits before exec.
    unsafe {
        cmd.pre_exec(|| {
            for (resource, limit) in [
                (libc::RLIMIT_CORE, 0),
                (libc::RLIMIT_NOFILE, 256),
                (libc::RLIMIT_AS, 2_u64 << 30),
                (libc::RLIMIT_FSIZE, 64 << 20),
            ] {
                let r = libc::rlimit {
                    rlim_cur: limit as _,
                    rlim_max: limit as _,
                };
                if libc::setrlimit(resource, &r) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let child = cmd.spawn().map_err(|_| "recipe isolation unavailable")?;
    Ok(Running {
        child,
        _copy: copy,
        deadline: Instant::now() + Duration::from_secs(seconds.into()),
    })
}
fn drain(mut pipe: impl Read + Send + 'static) -> thread::JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = (&mut pipe).take(TOOL_BYTES as u64).read_to_end(&mut buf);
        let _ = io::copy(&mut pipe, &mut io::sink());
        buf
    })
}
impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            // SAFETY: unreaped child is the leader of a private process group.
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.wait();
        }
    }
}
impl Running {
    pub(super) fn finish(
        mut self,
        mut live: impl FnMut() -> bool,
    ) -> Result<(bool, String), String> {
        let out = drain(self.child.stdout.take().ok_or(DENY)?);
        let err = drain(self.child.stderr.take().ok_or(DENY)?);
        loop {
            if !live() {
                return Err("cancelled".into());
            }
            if Instant::now() >= self.deadline {
                return Err("timed out".into());
            }
            if let Some(status) = self.child.try_wait().map_err(|_| DENY)? {
                let mut bytes = out.join().map_err(|_| DENY)?;
                bytes.extend(err.join().map_err(|_| DENY)?);
                return Ok((
                    status.success(),
                    excerpt(format!("{status}\n{}", String::from_utf8_lossy(&bytes))),
                ));
            }
            thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn descendants(pid: u32, ids: &mut Vec<u32>) {
        if let Ok(list) = disk::read_to_string(format!("/proc/{pid}/task/{pid}/children")) {
            for child in list.split_whitespace().filter_map(|s| s.parse().ok()) {
                ids.push(child);
                descendants(child, ids);
            }
        }
    }
    #[test]
    fn missing_and_restricted_helpers_disable_actions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fake-bwrap");
        let helper = path.to_str().unwrap();
        assert_disabled(probe_with(helper).unwrap_err());
        for (diagnostic, expected) in [
            ("Unknown option --size", "--size"),
            (
                "loopback: Failed RTM_NEWADDR: Operation not permitted",
                "network namespace",
            ),
            ("Operation not permitted", "isolated environment"),
        ] {
            disk::write(
                &path,
                format!("#!/bin/sh\necho 'bwrap: {diagnostic}' >&2\nexit 1\n"),
            )
            .unwrap();
            disk::set_permissions(&path, disk::Permissions::from_mode(0o700)).unwrap();
            let reason = probe_with(helper).unwrap_err();
            assert!(reason.contains(expected), "{reason}");
            assert_disabled(reason);
        }
    }

    #[test]
    fn timeout_and_cancellation_kill_descendants() {
        for timeout in [true, false] {
            let copy = tempfile::tempdir().unwrap();
            disk::write(copy.path().join("Makefile"), "all:\n\t@sleep 30 & wait\n").unwrap();
            let p = launch(
                &Recipe {
                    name: "test".into(),
                    program: "/usr/bin/make".into(),
                    args: vec![],
                    seconds: if timeout { 1 } else { 10 },
                },
                copy,
            );
            if let Err(reason) = capability() {
                assert_disabled(reason);
                assert!(p.is_err_and(|message| message == UNAVAILABLE));
                continue;
            }
            let p = p.unwrap();
            let pid = p.child.id();
            let mut ids = vec![];
            for _ in 0..40 {
                ids.clear();
                descendants(pid, &mut ids);
                if ids.len() >= 4 {
                    break;
                }
                thread::sleep(Duration::from_millis(15));
            }
            assert!(ids.len() >= 4, "fixture failed to spawn descendants");
            assert_eq!(
                p.finish(|| timeout).unwrap_err(),
                if timeout { "timed out" } else { "cancelled" }
            );
            for id in ids {
                let running = || {
                    disk::read_to_string(format!("/proc/{id}/stat"))
                        .is_ok_and(|s| !s.contains(") Z "))
                };
                for _ in 0..50 {
                    if !running() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                assert!(!running(), "live descendant {id}");
            }
        }
    }
}
