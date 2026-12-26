use super::*;

fn words(values: &[&str]) -> Vec<OsString> {
    values.iter().map(OsString::from).collect()
}

#[test]
fn cli_verbs_are_recognised_but_a_folder_named_agent_still_opens() {
    for verb in [
        vec!["agent", "list"],
        vec!["task", "report"],
        vec!["hook", "codex", "turn"],
        vec!["mcp"],
    ] {
        assert!(cli_call(&words(&verb)), "{verb:?}");
    }
    for values in [
        vec!["mcp", "extra"],
        vec!["agent"],
        vec!["task"],
        vec!["role", "list"],
        vec!["skill", "read"],
        vec!["."],
        vec!["file"],
        vec!["work", "list"],
    ] {
        assert!(!cli_call(&words(&values)), "{values:?}");
    }

    let temp = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(temp.path().join("agent")).expect("agent folder");
    std::fs::create_dir(temp.path().join("task")).expect("task folder");
    assert!(!cli_call_in(&words(&["agent", "bogus"]), temp.path()));
    assert!(!cli_call_in(&words(&["task", "bogus"]), temp.path()));
    assert!(cli_call_in(&words(&["agent", "list"]), temp.path()));
    assert!(cli_call_in(&words(&["task", "report"]), temp.path()));
    assert!(!cli_call_in(&words(&["agent"]), temp.path()));
}

#[test]
fn a_stale_task_update_keeps_the_current_task_in_the_cli_error_output() {
    let message = "task 3 is at revision 6, status in_progress";
    let error = CliError::new("stale_context", message, EXIT_REQUEST);
    let line = failure_line(
        words(&[
            "task",
            "update",
            "--task",
            "3",
            "--revision",
            "5",
            "--status",
            "waiting",
        ]),
        &error,
    );
    let parsed: Value = serde_json::from_str(&line).expect("agent errors are JSON");
    assert_eq!(parsed["ok"], false);
    assert_eq!(parsed["error"]["code"], "stale_context");
    assert_eq!(parsed["error"]["message"], message);
}

#[test]
fn cli_code_is_the_exit_code_as_a_number() {
    assert_eq!(cli_code(words(&["--version"])), 0);
    assert_eq!(cli_code(words(&["agent", "bogus"])), EXIT_USAGE);
    assert_eq!(cli_code(words(&["ping", "--wat"])), EXIT_USAGE);
}
