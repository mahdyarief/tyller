use super::*;

#[test]
fn interactive_search_reports_not_cancelled_when_it_runs_to_completion() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "Find Me\n").unwrap();
    let out = run_grep_interactive(
        "find me".into(),
        dir.path().to_string_lossy().into_owned(),
        None,
        None,
        &|| false,
    )
    .unwrap();
    assert!(!out.cancelled);
    assert_eq!(
        out.hits.len(),
        1,
        "smart-case: lowercase query matches any case"
    );
}
