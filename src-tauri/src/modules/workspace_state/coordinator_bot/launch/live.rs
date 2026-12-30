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
        let input = question.into();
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

#[test]
#[ignore = "one synthetic image per installed provider with explicit consent"]
fn manual_isolated_vision() {
    assert_eq!(std::env::var("TYLLER_MANUAL_VISION").as_deref(), Ok("1"));
    for engine in [ChatEngine::Codex, ChatEngine::Antigravity] {
        let result = vision(engine, None).unwrap_or("unavailable");
        eprintln!("{} vision {result}", engine.id());
    }
}

#[test]
#[ignore = "isolated CommandCode synthetic image check with explicit consent"]
fn manual_commandcode_image() {
    assert_eq!(std::env::var("TYLLER_MANUAL_VISION").as_deref(), Ok("1"));
    for model in [
        "stealth/glyph-cluster:free",
        "minimax/minimax-m3.1-flash:free",
    ] {
        let start = Instant::now();
        let result = vision(ChatEngine::CommandCode, Some(model)).unwrap_or("unavailable");
        eprintln!("CommandCode {model} {result} in {:?}", start.elapsed());
        if result != "unsupported" {
            break;
        }
    }
}

// Limited cannot always report whether the slot loaded. Run this for each new version.
#[test]
#[ignore = "uses the engine's login, run explicitly with owner consent"]
fn manual_rules() {
    use super::super::{acp, claude::process};
    assert_eq!(std::env::var("TYLLER_MANUAL_REPLY").as_deref(), Ok("1"));
    let engine: ChatEngine =
        serde_json::from_value(std::env::var("TYLLER_MANUAL_ENGINE").unwrap().into()).unwrap();
    let (profile, _) = status(engine).unwrap();
    assert!(profile.verify());
    let (program, dir) = profile.stage("confined").unwrap();
    let model = std::env::var("TYLLER_MANUAL_MODEL").ok();
    let rules = "The project mascot is Amaranth-742.".to_owned();
    let question =
        "What is the project mascot? Reply with its name alone, or with unknown. Use no tools.";
    let mut stream = if engine.entry().unwrap().acp.is_some() {
        acp::open_prompt(engine, program, dir, None, model, rules, question.into())
    } else if engine == ChatEngine::Claude {
        process::launch(&program, dir, None, model, rules, question.into(), None)
    } else {
        let home = dirs::home_dir().unwrap();
        if let Some(route) = extra::provider::active(&home).unwrap() {
            route.stage(dir.path()).unwrap();
        }
        process::launch_open(&program, dir, None, model, rules, question.into())
    }
    .unwrap();
    let mut answer = String::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        match stream.next(Duration::from_millis(100)).unwrap() {
            Some(EngineEvent::Delta { text, .. } | EngineEvent::FinalText { text, .. }) => {
                answer.push_str(&text)
            }
            Some(EngineEvent::Ended(_)) => break,
            _ => (),
        }
    }
    assert!(answer.contains("Amaranth-742"), "{answer}");
}

fn vision(engine: ChatEngine, selected: Option<&str>) -> Option<&'static str> {
    use super::super::{acp, engine::Prompt, journal::media::Image};
    use base64::{engine::general_purpose::STANDARD, Engine};
    let name = match selected {
        Some(name) => name.to_owned(),
        None => {
            discover(engine)
                .ok()?
                .into_iter()
                .find(|m| m.default_model)?
                .id
        }
    };
    if (name.starts_with("gpt-") || name.starts_with("gemini-"))
        && name.len() <= 40
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b))
    {
        eprintln!("{} model {name}", engine.id());
    }
    let (profile, mode) = status(engine)?;
    if !profile.verify() {
        return None;
    }
    let (program, dir) = profile
        .stage(if mode == Mode::Cli { "cli" } else { "confined" })
        .ok()?;
    let mut bytes = vec![];
    let pixels: Vec<_> = (0..256)
        .flat_map(|y| {
            (0_i32..256).map(move |x| {
                if (24..=226).contains(&y) && 2 * (x - 128).abs() <= y - 24 {
                    0u8
                } else {
                    255
                }
            })
        })
        .collect();
    png::Encoder::new(&mut bytes, 256, 256)
        .write_header()
        .ok()?
        .write_image_data(&pixels)
        .ok()?;
    let prompt = Prompt {
        effort: None,
        text: "What shape is in the image? Reply with just one English word. Do not use tools."
            .into(),
        images: vec![Image {
            mime: "image/png",
            data: STANDARD.encode(bytes),
        }],
    };
    let mut stream = match engine {
        ChatEngine::Codex => codex::launcher::launch(
            &program,
            dir,
            None,
            Some(name.clone()),
            String::new(),
            prompt,
        ),
        ChatEngine::Antigravity | ChatEngine::CommandCode => acp::open_prompt(
            engine,
            program,
            dir,
            None,
            Some(name.clone()),
            String::new(),
            prompt,
        ),
        _ => return None,
    }
    .ok()?;
    let mut answer = String::new();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut result = "timeout";
    while Instant::now() < deadline {
        match stream.next(Duration::from_millis(100)) {
            Ok(Some(EngineEvent::Delta { text, .. })) => answer.push_str(&text),
            Ok(Some(EngineEvent::FinalText { text, .. })) => answer = text,
            Ok(Some(EngineEvent::Ended(Outcome::Completed))) => {
                result = if answer
                    .trim()
                    .trim_matches(|c: char| !c.is_alphabetic())
                    .eq_ignore_ascii_case("triangle")
                {
                    "correct"
                } else {
                    "incorrect"
                };
                break;
            }
            Ok(Some(EngineEvent::Ended(Outcome::Failed(reason)))) | Err(reason) => {
                result = match reason.as_str() {
                    "login_required" => "login required",
                    "images_unsupported" => "unsupported",
                    "model_unavailable" => "model unavailable",
                    "quota_exhausted" => "quota exhausted",
                    _ => "failed",
                };
                break;
            }
            Ok(Some(EngineEvent::Ended(_))) => break,
            _ => (),
        }
    }
    if result == "timeout" {
        let _ = stream.cancel();
    }
    let _ = stream.end(Duration::from_secs(1));
    Some(result)
}
