use super::*;
use engine::{EngineEvent, Outcome, Stream};
use std::{collections::VecDeque, time::Duration};

pub(in super::super) const ENTRY: Entry = Entry {
    id: ChatEngine::new("test-agent"),
    label: "Fixture",
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    program: "test-agent",
    #[cfg(unix)]
    instructions: Some(&instructions::Slot::File("--rules-file")),
    isolated: false,
    checks_effort: false,
    images: false,
    model_id: models::safe,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    route: None,
    available: || true,
    catalog: |_| Ok(((PathBuf::from("fixture"), "1"), models)),
    adapter: |r| {
        if r.bridge.is_some() || r.resume.is_some() {
            return Err("invalid_params".into());
        }
        Ok(Box::new(Fixture(VecDeque::from([
            EngineEvent::Started {
                thread: "fixture".into(),
                turn: "one".into(),
            },
            EngineEvent::FinalText {
                item: "answer".into(),
                text: format!(
                    "{} {}",
                    r.model.as_deref().unwrap_or("default"),
                    r.input.text
                ),
            },
            EngineEvent::Ended(Outcome::Completed),
        ]))))
    },
    resume: false,
    tools: false,
    stream: true,
    destination: "fixture",
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    profile: None,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    launcher: None,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    discover: |engine, _, _, _| models(engine),
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    full: acp::full,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    acp: None,
    #[cfg(unix)]
    failure: |_| "engine_failed".into(),
};

pub(super) fn models(_: ChatEngine) -> Result<Vec<ChatModel>, String> {
    Ok(["small", "large"]
        .into_iter()
        .map(|id| ChatModel {
            probe: false,
            efforts: vec!["low".into(), "high".into()],
            default_effort: None,
            images: crate::modules::workspace_state::coordinator_bot::ImageSupport::Unknown,
            default_model: false,
            id: id.into(),
            label: id.into(),
        })
        .collect())
}
struct Fixture(VecDeque<EngineEvent>);
impl Stream for Fixture {
    fn next(&mut self, _: Duration) -> Result<Option<EngineEvent>, String> {
        Ok(self.0.pop_front())
    }
    fn end(self: Box<Self>, _: Duration) -> Result<(), String> {
        Ok(())
    }
    fn cancel(&mut self) -> Result<(), String> {
        Ok(())
    }
}
