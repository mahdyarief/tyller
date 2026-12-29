use super::{grant::LaunchProof, TurnKey};
use std::time::Duration;

// ACP and image prompts nest JSON inside JSON. Allow up to 4x escaped
// context and 4x escaped input plus framing, independently of response caps.
#[cfg(unix)]
pub(super) const PROMPT_BYTES: usize = 4 * (super::CONTEXT_BYTES + super::INPUT_BYTES) + 16 * 1024;

/// How long an engine may say nothing during a turn. A tool call can be silent
/// for its whole run: Claude's shell allows 10 minutes, as does a pending
/// approval, and ACP engines set no limit. The chat text repeats this number.
#[cfg(unix)]
pub(super) const SILENCE: Duration = Duration::from_secs(30 * 60);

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
    Started {
        thread: String,
        turn: String,
    },
    Activity(&'static str),
    Tool(&'static str),
    Delta {
        item: String,
        text: String,
    },
    FinalText {
        item: String,
        text: String,
    },
    /// A tool start, beside the live `Tool` or `Activity`. Every report of one
    /// call repeats its ID. Without an ID calls cannot be told apart.
    Step {
        id: Option<String>,
        label: &'static str,
    },
    /// The engine said whether a message is the answer or commentary.
    Phase {
        item: String,
        answer: bool,
    },
    Ended(Outcome),
}

#[cfg(unix)]
impl EngineEvent {
    // Only host constants cross the UI boundary. ACP titles can contain
    // prompt text, paths, URLs and shell commands after the tool name.
    pub(super) fn tool(value: &serde_json::Value) -> Self {
        let raw = value
            .as_str()
            .unwrap_or_default()
            .split(':')
            .next()
            .unwrap_or_default()
            .trim();
        let raw = raw
            .strip_prefix("mcp__tyller__")
            .or_else(|| raw.strip_prefix("tyller_"))
            .unwrap_or(raw);
        let name = super::policy::bridge_tools()
            .chain([
                "Vision",
                "activate_skill",
                "ask_user_question",
                "code_mode",
                "Read",
                "Write",
                "Edit",
                "List",
                "Shell",
                "Monitor",
                "Search",
                "Glob",
                "Fetch",
                "Agent",
                "Command",
                "Diagnostics",
                "Updating todos",
                "Ask",
                "Sleep",
                "Tool search",
                "read_file",
                "write_file",
                "edit_file",
                "web_search",
                "web_fetch",
                "search_tools",
                "tool_search",
                "codemode",
                "batch",
                "bash",
                "grep",
            ])
            .find(|known| raw.eq_ignore_ascii_case(known));
        name.map_or(Self::Activity("tool"), Self::Tool)
    }

    pub(super) fn step(id: &serde_json::Value, name: &serde_json::Value) -> Self {
        Self::Step {
            id: id
                .as_str()
                .filter(|s| !s.is_empty() && s.len() <= 256)
                .map(Into::into),
            label: match Self::tool(name) {
                Self::Tool(name) => name,
                _ => "tool",
            },
        }
    }
}

pub trait Adapter: Send + Sync {
    fn start(&self, request: Start) -> Result<Box<dyn Stream>, String>;
}

/// Bound each wait so Stop can preempt a silent engine. EOF without Ended is an error.
pub trait Stream: Send {
    fn turn_context(&self) -> Option<&super::TurnContext> {
        None
    }
    fn stats(&self) -> Option<super::ReplyStats> {
        None
    }
    fn before_prompt(&self) -> bool {
        false
    }
    fn exited(&self) -> bool {
        false
    }
    /// The turn passed `SILENCE` without any output.
    fn silent(&self) -> bool {
        false
    }
    /// Why an unfinished turn ended, when the host knows.
    fn cause(&self) -> Option<&'static str> {
        if self.silent() {
            return Some("engine_silent");
        }
        self.exited().then_some("engine_exit")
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
    pub effort: Option<String>,
    pub text: String,
    pub images: Vec<Image>,
}

impl From<&str> for Prompt {
    fn from(text: &str) -> Self {
        Self {
            effort: None,
            text: text.into(),
            images: vec![],
        }
    }
}

impl Prompt {
    pub(super) fn context(&self, mut context: String) -> String {
        if !self.images.is_empty() {
            context.push_str(
                "\n[Image #N] refers to the Nth attached image in this message, starting at 1.",
            );
        }
        context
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
            effort: None,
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
    fn image_numbers_describe_only_the_current_attachments() {
        let mut input = Prompt::from("compare [Image #2] with [Image #1]");
        assert_eq!(input.context("context".into()), "context");
        for data in ["first", "second"] {
            input.images.push(Image {
                mime: "image/png",
                data: data.into(),
            });
        }
        assert!(input.context("context".into()).contains("[Image #N]"));
        assert_eq!(input.text, "compare [Image #2] with [Image #1]");
        assert_eq!(input.images[0].data, "first");
        assert_eq!(input.images[1].data, "second");
    }

    #[test]
    fn model_support_follows_exact_choices_and_defaults() {
        let engine = ChatEngine::Codex;
        let rows = [
            ChatModel {
                probe: false,
                efforts: vec![],
                default_effort: None,
                id: "a".into(),
                label: "A".into(),
                default_model: true,
                images: ImageSupport::advertised(&json!({"inputModalities":["text"]})),
            },
            ChatModel {
                probe: false,
                efforts: vec![],
                default_effort: None,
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
