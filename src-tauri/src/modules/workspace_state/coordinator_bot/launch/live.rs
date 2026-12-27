//! Explicit manual verification only. No project, tools, account output or transcript.
use super::*;
use crate::modules::workspace_state::coordinator_bot::engine::{EngineEvent, Outcome};
use std::time::{Duration, Instant};

#[test]
#[ignore = "uses paid CLI accounts, run explicitly with owner consent"]
fn manual_isolated_reply() {
    isolated("Reply only with OK.", "", None);
}

#[test]
#[ignore = "uses paid CLI accounts, run explicitly with owner consent"]
fn manual_isolated_memory() {
    use super::super::{context, memory};
    let temp = tempfile::tempdir().unwrap();
    memory::Document::load(temp.path(), "index")
        .unwrap()
        .save(temp.path(), "The synthetic project mascot is Amaranth-742.")
        .unwrap();
    let notes = memory::notes(temp.path()).unwrap();
    let context = context::empty(&context::Policy::default(), &notes);
    isolated(
        "What is the project mascot? Reply with its name alone.",
        &context,
        Some("Amaranth-742"),
    );
}

fn isolated(question: &str, context: &str, expected: Option<&str>) {
    assert_eq!(std::env::var("TYLLER_MANUAL_REPLY").as_deref(), Ok("1"));
    let mut passed = 0;
    for engine in [ChatEngine::Codex, ChatEngine::Claude] {
        let Some((profile, mode)) = status(engine) else {
            continue;
        };
        if !profile.verify() {
            continue;
        }
        let (program, dir) = profile
            .stage(if mode == Mode::Cli { "cli" } else { "confined" })
            .unwrap();
        let input = question.to_owned();
        let stream = match engine {
            ChatEngine::Codex => {
                codex::launcher::launch(&program, dir, None, None, context.to_owned(), input)
            }
            ChatEngine::Claude => {
                claude::process::launch(&program, dir, None, None, context.to_owned(), input, None)
            }
            _ => unreachable!(),
        };
        let Ok(mut stream) = stream else { continue };
        let deadline = Instant::now() + Duration::from_secs(35);
        let mut answered = false;
        let mut completed = false;
        while Instant::now() < deadline {
            match stream.next(Duration::from_millis(100)) {
                Ok(Some(EngineEvent::FinalText { text, .. })) => {
                    answered |=
                        expected.map_or(!text.trim().is_empty(), |answer| text.contains(answer))
                }
                Ok(Some(EngineEvent::Ended(Outcome::Completed))) => {
                    completed = true;
                    break;
                }
                Ok(Some(EngineEvent::Ended(_))) | Err(_) => break,
                _ => (),
            }
        }
        if !completed {
            let _ = stream.cancel();
        }
        let ended = stream.end(Duration::from_secs(1)).is_ok();
        let ok = answered && completed && ended;
        eprintln!(
            "{} isolated reply success {ok}",
            engine.entry().unwrap().label
        );
        passed += usize::from(ok);
    }
    assert_eq!(passed, 2);
}
