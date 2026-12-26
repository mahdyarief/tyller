//! Bounded one-shot process runner shared by the shell tool and git.
//!
//! Costs two short-lived reader threads per call (the old runners used four)
//! and never waits on a pipe that a surviving grandchild keeps open: output is
//! collected with a grace deadline once the child is gone.

use std::io;
use std::process::Command;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use shared_child::SharedChild;

use super::group::ProcessGroup;
use tyller_workspace_core::exec::capture::{
    collect, feed_stdin, spawn_reader, EXITED_DRAIN_GRACE, KILLED_DRAIN_GRACE,
};

const CANCEL_POLL: Duration = Duration::from_millis(50);

#[derive(Clone, Copy)]
pub struct Limits {
    pub stdout: usize,
    pub stderr: usize,
    /// Kill the child as soon as stdout passes its cap instead of letting it
    /// run on for output nobody will read.
    pub stop_on_stdout_cap: bool,
}

#[derive(Debug, Default)]
pub struct Captured {
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub stdout_truncated: bool,
    pub stderr_truncated: bool,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
}

/// `cmd` must already pipe stdout and stderr. Blocks the calling thread, so run
/// it on the blocking pool.
pub fn run(cmd: &mut Command, timeout: Duration, limits: Limits) -> io::Result<Captured> {
    run_with_input(cmd, timeout, limits, None)
}

/// Like `run`, with optional bytes written to the child's stdin (`cmd` must
/// pipe stdin when `input` is given).
pub fn run_with_input(
    cmd: &mut Command,
    timeout: Duration,
    limits: Limits,
    input: Option<Vec<u8>>,
) -> io::Result<Captured> {
    run_with_cancellation(cmd, timeout, limits, input, None)
}

pub(crate) fn run_with_cancellation(
    cmd: &mut Command,
    timeout: Duration,
    limits: Limits,
    input: Option<Vec<u8>>,
    cancelled: Option<&dyn Fn() -> bool>,
) -> io::Result<Captured> {
    let cancellation = || io::Error::new(io::ErrorKind::Interrupted, "turn cancelled");
    if cancelled.is_some_and(|check| check()) {
        return Err(cancellation());
    }

    let group = if cancelled.is_some() {
        Some(Arc::new(ProcessGroup::spawn(cmd)?))
    } else {
        None
    };
    let child = match &group {
        Some(group) => Arc::clone(&group.child),
        None => Arc::new(SharedChild::spawn(cmd)?),
    };
    let terminate = || {
        if let Some(group) = &group {
            group.finish()
        } else {
            let _ = child.kill();
            child.wait()
        }
    };
    let fail = |error| {
        let _ = terminate();
        error
    };
    let stdout = child
        .take_stdout()
        .ok_or_else(|| fail(io::Error::other("no stdout pipe")))?;
    let stderr = child
        .take_stderr()
        .ok_or_else(|| fail(io::Error::other("no stderr pipe")))?;
    let on_cap = limits.stop_on_stdout_cap.then(|| {
        let group = group.clone();
        let child = child.clone();
        Box::new(move || {
            if let Some(group) = group {
                group.kill();
            } else {
                let _ = child.kill();
            }
        }) as Box<dyn FnOnce() + Send>
    });
    let stdout_reader =
        spawn_reader("tyller-cap-out", stdout, limits.stdout, on_cap).map_err(fail)?;
    let stderr_reader =
        spawn_reader("tyller-cap-err", stderr, limits.stderr, None).map_err(fail)?;
    if let Some(input) = input {
        feed_stdin(&child, input).map_err(fail)?;
    }

    let (out, err, exit_code, timed_out) =
        if let (Some(group), Some(cancelled)) = (&group, cancelled) {
            let deadline = Instant::now() + timeout;
            let exited = loop {
                if cancelled() {
                    return Err(fail(cancellation()));
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                #[cfg(unix)]
                let exited = group.has_exited(false).map_err(fail)?;
                #[cfg(windows)]
                let exited = child.try_wait().map_err(fail)?.is_some();
                if exited || remaining.is_zero() {
                    break exited;
                }
                thread::sleep(CANCEL_POLL.min(remaining));
            };

            let mut timed_out = !exited;
            if exited {
                // Keep the process group owned until output collection finishes, even
                // after the root shell exits. Apply a single grace to both pipes.
                let drain_deadline = (Instant::now() + EXITED_DRAIN_GRACE).min(deadline);
                for reader in [&stdout_reader, &stderr_reader] {
                    loop {
                        if cancelled() {
                            return Err(fail(cancellation()));
                        }
                        let wait = drain_deadline.saturating_duration_since(Instant::now());
                        match reader.done.recv_timeout(CANCEL_POLL.min(wait)) {
                            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                            Err(mpsc::RecvTimeoutError::Timeout) if wait.is_zero() => {
                                timed_out = drain_deadline == deadline;
                                break;
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => {}
                        }
                    }
                }
            }
            if cancelled() {
                return Err(fail(cancellation()));
            }
            let status = group.finish()?;
            let grace = if !exited {
                KILLED_DRAIN_GRACE
            } else {
                Duration::ZERO
            };
            (
                collect(&stdout_reader, grace),
                collect(&stderr_reader, grace),
                if timed_out { None } else { status.code() },
                timed_out,
            )
        } else {
            let (exit_code, timed_out) = match child.wait_timeout(timeout).map_err(fail)? {
                Some(status) => (status.code(), false),
                None => {
                    let _ = terminate();
                    (None, true)
                }
            };
            let grace = if timed_out {
                KILLED_DRAIN_GRACE
            } else {
                EXITED_DRAIN_GRACE
            };
            (
                collect(&stdout_reader, grace),
                collect(&stderr_reader, grace),
                exit_code,
                timed_out,
            )
        };
    Ok(Captured {
        stdout: out.bytes,
        stderr: err.bytes,
        stdout_truncated: out.truncated,
        stderr_truncated: err.truncated,
        exit_code,
        timed_out,
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::time::Instant;

    fn sh(script: &str) -> Command {
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(script)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }

    const LIMITS: Limits = Limits {
        stdout: 1024,
        stderr: 1024,
        stop_on_stdout_cap: false,
    };

    #[test]
    fn captures_both_streams_and_the_exit_code() {
        let out = run(
            &mut sh("printf out; printf err >&2; exit 3"),
            Duration::from_secs(5),
            LIMITS,
        )
        .unwrap();
        assert_eq!(out.stdout, b"out");
        assert_eq!(out.stderr, b"err");
        assert_eq!(out.exit_code, Some(3));
        assert!(!out.timed_out);
    }

    #[test]
    fn caps_each_stream_and_reports_truncation_without_stalling_the_child() {
        let out = run(
            &mut sh("head -c 200000 /dev/zero; head -c 5000 /dev/zero >&2"),
            Duration::from_secs(10),
            LIMITS,
        )
        .unwrap();
        assert_eq!(out.stdout.len(), 1024);
        assert!(out.stdout_truncated);
        assert_eq!(out.stderr.len(), 1024);
        assert!(out.stderr_truncated);
        assert_eq!(out.exit_code, Some(0));
    }

    #[test]
    fn a_child_can_be_stopped_the_moment_it_exceeds_the_stdout_cap() {
        let started = Instant::now();
        let out = run(
            &mut sh("yes | head -c 100000000"),
            Duration::from_secs(30),
            Limits {
                stdout: 4096,
                stderr: 1024,
                stop_on_stdout_cap: true,
            },
        )
        .unwrap();
        assert!(out.stdout_truncated);
        assert_eq!(out.stdout.len(), 4096);
        assert!(!out.timed_out);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn kills_a_child_that_outlives_the_timeout() {
        let started = Instant::now();
        let out = run(&mut sh("sleep 30"), Duration::from_millis(200), LIMITS).unwrap();
        assert!(out.timed_out);
        assert_eq!(out.exit_code, None);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_backgrounded_grandchild_holding_the_pipes_does_not_pin_the_caller() {
        let started = Instant::now();
        let out = run(
            &mut sh("printf done; sleep 30 &"),
            Duration::from_secs(10),
            LIMITS,
        )
        .unwrap();
        assert_eq!(out.exit_code, Some(0));
        assert!(!out.timed_out);
        assert_eq!(out.stdout, b"done", "output written before exit is kept");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "returned after {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn input_reaches_the_child_stdin_and_is_closed() {
        let mut cmd = Command::new("/bin/cat");
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let payload = vec![b'x'; 300_000];
        let out = run_with_input(
            &mut cmd,
            Duration::from_secs(10),
            Limits {
                stdout: 1_000_000,
                stderr: 1024,
                stop_on_stdout_cap: false,
            },
            Some(payload.clone()),
        )
        .unwrap();
        assert_eq!(out.exit_code, Some(0));
        assert_eq!(out.stdout, payload);
    }

    #[test]
    fn a_child_that_ignores_stdin_does_not_block_the_caller() {
        let mut cmd = sh("exit 0");
        cmd.stdin(Stdio::piped());
        let started = Instant::now();
        let out = run_with_input(
            &mut cmd,
            Duration::from_secs(10),
            LIMITS,
            Some(vec![0u8; 2_000_000]),
        )
        .unwrap();
        assert_eq!(out.exit_code, Some(0));
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn spawn_failure_is_an_error() {
        let mut cmd = Command::new("/definitely/not/a/binary");
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        assert!(run(&mut cmd, Duration::from_secs(1), LIMITS).is_err());
    }
}

#[cfg(all(test, unix))]
#[path = "tests/cancellable_capture.rs"]
mod cancellable_capture_tests;
