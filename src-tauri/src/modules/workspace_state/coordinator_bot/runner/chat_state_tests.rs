use super::*;
use chat_state::{chat_state, note, Activity, ChatState};

#[test]
fn the_board_follows_a_turn_from_its_queue_to_its_end() {
    let (s, h) = setup();
    let shown = || chat_state("space", 1).unwrap();
    let state = |activity, since, queued| ChatState {
        activity,
        since,
        queued,
    };
    assert!(note(&s, 1));
    assert_eq!(shown(), state(Activity::Idle, None, 0));
    assert!(chat_state("space", 2).is_none(), "another activation");

    let first = send(&s, &h, "1", "wait");
    wait_for("engine start", || {
        h.data.lock().unwrap().calls.contains(&"start")
    });
    assert!(note(&s, 10));
    assert_eq!(shown(), state(Activity::Working, Some(10), 0));
    assert!(!note(&s, 20), "the same turn goes on");
    let second = send(&s, &h, "2", "finish");
    assert!(note(&s, 30));
    assert_eq!(shown(), state(Activity::Working, Some(10), 1));
    for turn in [second, first] {
        let stop = ChatAction::Stop {
            turn,
            generation: 0,
        };
        dispatch_slot(s.clone(), h.clone(), context(), stop).unwrap();
    }
    idle(&s);
    assert!(note(&s, 40));
    assert_eq!(shown(), state(Activity::Idle, Some(40), 0));

    s.lock().unwrap().as_mut().unwrap().blocked = true;
    assert!(note(&s, 50));
    assert_eq!(shown(), state(Activity::Failed, Some(50), 0));
    chat_state::forget(&context().space);
    assert!(chat_state("space", 1).is_none());
}
