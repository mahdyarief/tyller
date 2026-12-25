use super::*;

fn run(cmd: &str, timeout_secs: u64) -> CommandOutput {
    run_blocking_inner(
        cmd.into(),
        None,
        WorkspaceEnv::Local,
        Duration::from_secs(timeout_secs),
        None,
    )
    .expect("run")
}

#[test]
fn run_blocking_captures_stdout_and_zero_exit() {
    let out = run("printf 'hello\\n'", 5);
    assert_eq!(out.stdout, "hello\n");
    assert_eq!(out.exit_code, Some(0));
    assert!(!out.timed_out);
    assert!(!out.truncated);
}

#[test]
fn run_blocking_captures_stderr_and_nonzero_exit() {
    let out = run("printf 'oops\\n' >&2; exit 3", 5);
    assert!(out.stderr.contains("oops"));
    assert_eq!(out.exit_code, Some(3));
}

#[test]
fn run_blocking_times_out_long_running_command() {
    let out = run("sleep 10", 1);
    assert!(out.timed_out);
    assert_eq!(out.exit_code, None);
}

#[test]
fn run_blocking_truncates_huge_output() {
    let big = MAX_OUTPUT_BYTES + 4096;
    let out = run(&format!("head -c {big} /dev/zero"), 10);
    assert!(out.truncated);
    assert!(out.stdout.len() <= MAX_OUTPUT_BYTES);
}

#[test]
fn build_oneshot_command_uses_sh_minus_c_on_unix() {
    let cmd = build_oneshot_command("echo hi", &WorkspaceEnv::Local, None).unwrap();
    assert_eq!(cmd.get_program(), "/bin/sh");
    let args: Vec<_> = cmd.get_args().collect();
    assert_eq!(args, vec!["-c", "echo hi"]);
}
