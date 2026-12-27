//! Explicit manual verification only. No project, tools, account output or transcript.
use super::*;
use crate::modules::workspace_state::coordinator_bot::engine::{EngineEvent, Outcome};
use std::time::{Duration, Instant};

#[test]
#[ignore = "uses paid CLI accounts, run explicitly with owner consent"]
fn manual_isolated_reply() {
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
        let input = "Reply only with OK.".to_owned();
        let stream = match engine {
            ChatEngine::Codex => {
                codex::launcher::launch(&program, dir, None, None, String::new(), input)
            }
            ChatEngine::Claude => {
                claude::process::launch(&program, dir, None, None, String::new(), input, None)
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
                    answered |= !text.trim().is_empty()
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
