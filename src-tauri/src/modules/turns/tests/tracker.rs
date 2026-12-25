use super::*;
use Doing::{Asking, Resting, Working};

fn story(tracker: &mut Tracker, pty: u32, steps: &[(Doing, u64)]) -> String {
    steps
        .iter()
        .flat_map(|(doing, turn)| tracker.see(pty, *doing, *turn))
        .map(|edge| match edge {
            Edge::Began => 'B',
            Edge::Ended => 'E',
        })
        .collect()
}

#[test]
fn a_question_in_the_middle_is_the_same_turn() {
    let steps = [
        (Resting, 0),
        (Working, 1),
        (Asking, 1),
        (Working, 1),
        (Resting, 1),
    ];
    assert_eq!(story(&mut Tracker::default(), 1, &steps), "BE");
}

#[test]
fn waiting_for_the_next_message_is_not_a_turn() {
    let steps = [(Working, 1), (Resting, 1), (Asking, 1), (Working, 2)];
    assert_eq!(story(&mut Tracker::default(), 1, &steps), "BEB");
}

#[test]
fn a_new_message_after_an_interrupt_starts_a_new_turn() {
    let steps = [(Working, 1), (Working, 1), (Working, 2), (Resting, 2)];
    assert_eq!(story(&mut Tracker::default(), 1, &steps), "BEBE");
}

#[test]
fn closing_the_terminal_ends_the_turn_once() {
    let mut tracker = Tracker::default();
    story(&mut tracker, 1, &[(Working, 1)]);
    assert_eq!(tracker.gone(1), Some(Edge::Ended));
    assert_eq!(tracker.gone(1), None);
}

#[test]
fn two_agents_have_two_turns() {
    let mut tracker = Tracker::default();
    assert_eq!(story(&mut tracker, 1, &[(Working, 1)]), "B");
    assert_eq!(story(&mut tracker, 2, &[(Working, 1)]), "B");
    assert_eq!(story(&mut tracker, 1, &[(Resting, 1)]), "E");
    assert_eq!(story(&mut tracker, 2, &[(Working, 1)]), "");
}
