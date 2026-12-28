use super::{grant::LaunchProof, TurnKey};
use std::time::Duration;

#[cfg_attr(
    not(unix),
    allow(
        dead_code,
        reason = "Only Unix engine adapters have a process transport"
    )
)]
pub struct Start<A = tauri::AppHandle> {
    pub app: A,
    pub key: TurnKey,
    pub model: Option<String>,
    pub context: String,
    pub input: Prompt,
    /// In-memory provider reference, never accepted over IPC or persisted.
    pub resume: Option<String>,
    pub bridge: Option<LaunchProof>,
}

#[cfg_attr(
    not(unix),
    allow(
        dead_code,
        reason = "Only Unix engine adapters have a process transport"
    )
)]
pub enum Outcome {
    Completed,
    Interrupted,
    Failed(String),
    Uncertain,
}

#[cfg_attr(
    not(unix),
    allow(
        dead_code,
        reason = "Only Unix engine adapters have a process transport"
    )
)]
pub enum EngineEvent {
    Started { thread: String, turn: String },
    Activity(&'static str),
    Delta { item: String, text: String },
    FinalText { item: String, text: String },
    Ended(Outcome),
}

pub trait Adapter: Send + Sync {
    fn start(&self, request: Start) -> Result<Box<dyn Stream>, String>;
}

/// Bound each wait so Stop can preempt a silent engine. EOF without Ended is an error.
pub trait Stream: Send {
    fn before_prompt(&self) -> bool {
        false
    }
    fn exited(&self) -> bool {
        false
    }
    fn next(&mut self, timeout: Duration) -> Result<Option<EngineEvent>, String>;
    fn cancel(&mut self) -> Result<(), String>;
    fn end(self: Box<Self>, timeout: Duration) -> Result<(), String>;
}

// The pure fixture transport needs no GUI runtime. Native adapters require the
// application handle to exchange a proof and never receive a fabricated one.
pub(super) type Request = Start<Option<tauri::AppHandle>>;
pub(super) fn native(adapter: &dyn Adapter, request: Request) -> Result<Box<dyn Stream>, String> {
    adapter.start(Start {
        app: request.app.ok_or("engine_unavailable")?,
        key: request.key,
        model: request.model,
        context: request.context,
        input: request.input,
        resume: request.resume,
        bridge: request.bridge,
    })
}
use super::{journal::media::Image, ChatEngine, ChatModel, ImageSupport};

pub struct Prompt {
    pub text: String,
    pub images: Vec<Image>,
}

impl From<&str> for Prompt {
    fn from(text: &str) -> Self {
        Self {
            text: text.into(),
            images: vec![],
        }
    }
}

#[cfg(unix)]
impl Prompt {
    pub(super) fn allowance(&self) -> usize {
        self.images
            .iter()
            .map(|image| image.data.len() + 128)
            .sum::<usize>()
            .min(8 * 1024 * 1024 + 528)
    }
    #[cfg(test)]
    pub(super) fn fixture(text: &str) -> Self {
        Self {
            text: text.into(),
            images: vec![Image {
                mime: "image/png",
                data: "YWJj".into(),
            }],
        }
    }
}

impl ImageSupport {
    #[cfg(any(unix, test))]
    pub(super) fn advertised(row: &serde_json::Value) -> Self {
        if let Some(inputs) = row["inputModalities"]
            .as_array()
            .or_else(|| row["modalities"]["input"].as_array())
        {
            if inputs.iter().any(|m| m == "image") {
                Self::Supported
            } else {
                Self::Unsupported
            }
        } else {
            Self::Unknown
        }
    }

    pub(super) fn resolve(engine: ChatEngine, model: Option<&str>, rows: &[ChatModel]) -> Self {
        if !matches!(
            engine,
            ChatEngine::Codex
                | ChatEngine::Claude
                | ChatEngine::OpenClaude
                | ChatEngine::Kilo
                | ChatEngine::Antigravity
                | ChatEngine::CommandCode
                | ChatEngine::OpenCode
        ) {
            return Self::Unsupported;
        }
        rows.iter()
            .find(|m| model.map_or(m.default_model, |id| m.id == id))
            .map_or(Self::Unknown, |m| m.images)
    }
}

pub(super) fn check_images(
    c: &super::Context,
    engine: ChatEngine,
    model: Option<&str>,
) -> Result<(), String> {
    if super::registry::models::image_support(c, engine, model) == ImageSupport::Unsupported {
        return Err("images_unsupported".into());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn exited(child: &std::process::Child) -> bool {
    // Keep the process-group leader unreaped until the adapter cleans up.
    let deadline = std::time::Instant::now() + Duration::from_millis(40);
    loop {
        let gone = unsafe {
            let mut info: libc::siginfo_t = std::mem::zeroed();
            libc::waitid(
                libc::P_PID,
                child.id(),
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            ) == 0
                && info.si_pid() == child.id() as libc::pid_t
        };
        if gone || std::time::Instant::now() >= deadline {
            return gone;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn model_support_follows_exact_choices_and_defaults() {
        let engine = ChatEngine::Codex;
        let rows = [
            ChatModel {
                id: "a".into(),
                label: "A".into(),
                default_model: true,
                images: ImageSupport::advertised(&json!({"inputModalities":["text"]})),
            },
            ChatModel {
                id: "b".into(),
                label: "B".into(),
                default_model: false,
                images: ImageSupport::advertised(&json!({"inputModalities":["text","image"]})),
            },
        ];
        assert_eq!(
            ImageSupport::resolve(engine, None, &rows),
            ImageSupport::Unsupported
        );
        assert_eq!(
            ImageSupport::resolve(engine, Some("b"), &rows),
            ImageSupport::Supported
        );
        assert_eq!(
            ImageSupport::resolve(engine, Some("other"), &rows),
            ImageSupport::Unknown
        );
        assert_eq!(ImageSupport::advertised(&json!({})), ImageSupport::Unknown);
    }
}
