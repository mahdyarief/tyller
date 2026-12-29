//! The chat is closed during a review and opened again after a restart.
use super::*;

fn turns(w: &Writer) -> Vec<(TurnState, Option<String>)> {
    let records = w.journal.page(None).unwrap().records.into_iter();
    let ended = records.filter_map(|r| match r.item {
        ChatItem::Turn { state, reason, .. } => Some((state, reason)),
        _ => None,
    });
    ended
        .filter(|(state, _)| !matches!(state, TurnState::Queued | TurnState::Running))
        .collect()
}

#[test]
fn a_review_without_a_word_is_no_failure_but_a_cut_one_is() {
    for grouped in [false, true] {
        for (end, silent) in [("no_answer", true), ("incomplete_reply", false)] {
            let (_dir, c, mut w, h) = setup(grouped);
            task(&h, 1, 0);
            event(&mut w, &c, "done", true);
            pass(&mut w, &h);
            *h.failure.lock().unwrap() = Some(end.into());
            w = run(w, &h);
            assert_eq!(w.wake.paused.is_none(), silent || !grouped, "{end}");
            drop(w);

            let w = open_after(&c, &h);
            let failed = (TurnState::Failed, Some(end.to_owned()));
            let expected = if silent {
                (TurnState::Completed, None)
            } else {
                failed
            };
            assert_eq!(turns(&w), [expected]);
            // Nothing was decided, so the report stays open. Nobody has to start it.
            assert_eq!(pending(&w), 1);
            let open = |line: &&String| line.contains("still needs a review");
            assert_eq!(notices(&w).iter().filter(open).count(), 0);
            assert_eq!(h.starts.load(SeqCst), 1);
        }
    }
}
