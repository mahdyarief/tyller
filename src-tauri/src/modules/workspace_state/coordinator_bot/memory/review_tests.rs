use super::*;

const TODAY: &str = "2026-03-02";

fn found(text: &str) -> Vec<(String, String)> {
    let pairs = pairs(text, TODAY).into_iter();
    pairs
        .map(|p| (fact(&p.older).to_owned(), fact(&p.newer).to_owned()))
        .collect()
}

#[test]
fn only_old_dated_notes_with_a_newer_twin_are_ever_considered() {
    let text = "- 2026-03-02 Monthly totals are exported as PDF files\n\
        - 2026-02-10 The warehouse opens at seven\n\
        - 2026-01-05 Monthly totals are exported as CSV files\n";
    assert_eq!(
        found(text),
        [(
            "Monthly totals are exported as CSV files".into(),
            "Monthly totals are exported as PDF files".into()
        )]
    );
    // Saved today, without a date, or a standing rule: it stays.
    for older in [
        "- 2026-03-02 Monthly totals are exported as CSV files",
        "Monthly totals are exported as CSV files",
        "- 2026-01-05 Never export monthly totals as CSV files",
        "- 2026-01-05 Monthly totals selalu exported as CSV files",
        "- 2026-01-05 Don't send monthly totals as CSV files",
    ] {
        let text = format!("- 2026-03-02 Monthly totals are exported as PDF files\n{older}\n");
        assert_eq!(found(&text), [], "{older}");
    }
    assert_eq!(found("- 2026-01-05 One lonely note\n"), []);
}

#[test]
fn a_run_takes_away_at_most_a_quarter_and_keeps_what_it_relied_on() {
    let line = |n: u32| format!("- 2026-01-{:02} note {n}", 30 - n);
    let text = (0..8).map(line).collect::<Vec<_>>().join("\n");
    let pick = |older, newer| {
        let pair = Pair {
            older: line(older),
            newer: line(newer),
        };
        (pair, Why::Same)
    };
    let unknown = (
        Pair {
            older: line(3),
            newer: "- 2026-01-01 invented".into(),
        },
        Why::Same,
    );
    let picks = vec![unknown, pick(2, 1), pick(1, 0), pick(5, 4), pick(7, 6)];
    let (left, gone) = retire(&text, picks);
    assert_eq!(gone, [pick(2, 1), pick(5, 4)]);
    assert_eq!(left.lines().count(), 6);
    assert!(left.contains(&line(1)) && left.lines().all(|l| text.contains(l)));
    let (left, gone) = retire(&[line(0), line(1)].join("\n"), vec![pick(1, 0)]);
    assert_eq!((left, gone.len()), (line(0), 1));
}

#[test]
fn the_last_thirty_runs_stay_on_disk() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..RUNS + 2 {
        let run = Run {
            id: format!("tidy-{n}"),
            at: n as u64,
            engine: ChatEngine::Codex,
            model: None,
            result: "Nothing to tidy".into(),
            gone: vec![],
            undone: false,
        };
        record(dir.path(), run.clone()).unwrap();
        record(dir.path(), run).unwrap();
    }
    let kept = runs(dir.path()).unwrap();
    assert_eq!((kept.len(), &kept[0].id[..]), (RUNS, "tidy-2"));
    std::fs::write(dir.path().join(FILE), "damaged").unwrap();
    assert!(runs(dir.path()).is_err(), "never overwritten unread");
}
