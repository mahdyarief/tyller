use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, PoisonError, RwLock};
use std::time::{Duration, Instant};

use memchr::memchr2;
use tyller_control_protocol::hook::clean_text;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const OSC_INTRO: u8 = b']';
const ST_FINAL: u8 = b'\\';

const OSC_MAX: usize = 2048;

/// Generic attention (OSC 9, or an OSC 777 that is not ours) repeats while an
/// agent waits: once the status is already `Waiting`, further requests inside
/// this window are the same moment of attention and are not re-emitted.
const ATTENTION_REPEAT: Duration = Duration::from_secs(3);

/// Terminal notifications from any program are limited to a burst per window,
/// and an identical one right after another is the same notification.
pub const NOTIFY_WINDOW: Duration = Duration::from_secs(10);
pub const NOTIFY_BURST: u8 = 5;
pub const NOTIFY_DUPLICATE: Duration = Duration::from_secs(1);
const MAX_NOTIFY_TITLE: usize = 256;
pub const MAX_NOTIFY_BODY: usize = 1024;

/// The built-in agents as (id, program), and Gemini CLI, which was one. All
/// that is known until `register_agents`, and in the terminal host.
pub const DEFAULT_AGENTS: &[(&str, &str)] = &[
    ("claude", "claude"),
    ("codex", "codex"),
    ("antigravity", "agy"),
    ("pi", "pi"),
    ("opencode", "opencode"),
    ("grok", "grok"),
    ("freebuff", "freebuff"),
    ("openclaude", "openclaude"),
    ("commandcode", "commandcode"),
    ("kilo", "kilo"),
    ("kilo", "kilocode"),
    ("gemini", "gemini"),
];

/// A program that starts agent `id`, taken from a registered command.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct KnownAgent {
    pub id: String,
    program: String,
    /// `program` is a script an interpreter runs, so only that very path counts.
    script: bool,
}

impl KnownAgent {
    /// `None` when the command has no word of its own, such as `node` or `ssh box`.
    pub fn new(id: &str, command: &str) -> Option<Self> {
        let (program, script) = commands(command, own_program)?;
        Some(Self {
            id: id.to_owned(),
            program,
            script,
        })
    }

    fn runs(&self, word: &str, base: &str, runner: bool) -> bool {
        if self.script {
            return runner && word == self.program;
        }
        // `codex@latest`
        base.strip_prefix(self.program.as_str())
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('@'))
    }

    /// `claude-code` is Claude, but `pi-hole` is not Pi. A person's own command
    /// has no such family.
    fn is_family_of(&self, base: &str) -> bool {
        self.program.len() > 2
            && DEFAULT_AGENTS
                .iter()
                .any(|(_, program)| *program == self.program)
            && base
                .strip_prefix(self.program.as_str())
                .is_some_and(|rest| rest.starts_with('-'))
    }
}

pub fn default_agents() -> Vec<KnownAgent> {
    DEFAULT_AGENTS
        .iter()
        .filter_map(|(id, program)| KnownAgent::new(id, program))
        .collect()
}

static REGISTERED: LazyLock<RwLock<Arc<[KnownAgent]>>> =
    LazyLock::new(|| RwLock::new(default_agents().into()));

/// Replaces what every terminal recognises, from its next command on. Where
/// two agents start the same program the first one counts.
pub fn register_agents(agents: Vec<KnownAgent>) {
    *REGISTERED.write().unwrap_or_else(PoisonError::into_inner) = agents.into();
}

pub fn registered_agents() -> Arc<[KnownAgent]> {
    REGISTERED
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Extensions of a Windows launcher shim or binary, or of a script `node` runs.
const LAUNCHER_EXTENSIONS: &[&str] = &[
    ".exe", ".cmd", ".bat", ".ps1", ".com", ".js", ".mjs", ".cjs",
];

// OSC 777 marker older agent hooks emit. Legacy 3-field `notify;Terax;<event>`
// (Claude) or 4-field `notify;Terax;<agent>;<event>` (Codex/Gemini/Pi).
const TYLLER_MARKER: &[u8] = b"notify;Terax;";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    Ground,
    Esc,
    Osc,
    OscEsc,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Working,
    Waiting,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Transition {
    Started { agent: String },
    Working,
    Attention,
    Finished,
    Exited,
}

#[derive(Clone, serde::Serialize)]
pub struct AgentSignal {
    pub id: u32,
    pub kind: &'static str,
    pub agent: Option<String>,
}

impl Transition {
    pub fn into_signal(self, id: u32) -> AgentSignal {
        match self {
            Transition::Started { agent } => AgentSignal {
                id,
                kind: "started",
                agent: Some(agent),
            },
            Transition::Working => AgentSignal {
                id,
                kind: "working",
                agent: None,
            },
            Transition::Attention => AgentSignal {
                id,
                kind: "attention",
                agent: None,
            },
            Transition::Finished => AgentSignal {
                id,
                kind: "finished",
                agent: None,
            },
            Transition::Exited => AgentSignal {
                id,
                kind: "exited",
                agent: None,
            },
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NotificationKind {
    Bell,
    Osc9,
    Osc99,
    Osc777,
}

/// A notification a program asked the terminal to show (bell, OSC 9, OSC 99 or
/// OSC 777), from any program rather than a known agent.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct TerminalNotification {
    pub kind: NotificationKind,
    pub title: Option<String>,
    pub body: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalNotificationEvent {
    pub pty_id: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub body: String,
    pub kind: NotificationKind,
}

impl TerminalNotification {
    pub fn into_event(self, pty_id: u32) -> TerminalNotificationEvent {
        TerminalNotificationEvent {
            pty_id,
            title: self.title,
            body: self.body,
            kind: self.kind,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Signal {
    Transition(Transition),
    Notification(TerminalNotification),
    /// The shell drew its prompt (OSC 133;A), so it is ready for input.
    Prompt,
}

/// What a structured agent hook means for the legacy state machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HookIntent {
    Start,
    Working,
    /// Tool and subagent traffic. Background hooks race the synchronous ones, so
    /// it can trail the request it belongs to and never changes the status.
    Activity,
    Attention,
    Finished,
    Quiet,
}

/// State shared between a PTY's reader thread (OSC detection) and the control
/// server (structured hooks), so the two sources agree on one agent per PTY.
#[derive(Default)]
pub struct AgentLink {
    armed: AtomicBool,
    hooked: AtomicBool,
    waiting: AtomicBool,
}

impl AgentLink {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn is_armed(&self) -> bool {
        self.armed.load(Ordering::Acquire)
    }

    /// True once a structured hook has reported for the running agent; OSC
    /// state hints are redundant from then on.
    pub fn is_hooked(&self) -> bool {
        self.hooked.load(Ordering::Acquire)
    }

    fn arm(&self) -> bool {
        let armed = self
            .armed
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_ok();
        if armed {
            self.hooked.store(false, Ordering::Release);
            self.waiting.store(false, Ordering::Release);
        }
        armed
    }

    fn disarm(&self) -> bool {
        let was_armed = self.armed.swap(false, Ordering::AcqRel);
        self.hooked.store(false, Ordering::Release);
        self.waiting.store(false, Ordering::Release);
        was_armed
    }

    /// Records a structured hook and returns the legacy transitions it implies.
    pub fn apply_hook(&self, agent: &str, intent: HookIntent) -> Vec<Transition> {
        let mut out = Vec::new();
        // Tool and notification hooks can trail the process exit; only hooks
        // that mark real agent state may start an agent.
        let starts = matches!(
            intent,
            HookIntent::Start | HookIntent::Working | HookIntent::Attention | HookIntent::Finished
        );
        if !starts && !self.is_armed() {
            return out;
        }
        if self.arm() {
            out.push(Transition::Started {
                agent: agent.to_string(),
            });
        }
        self.hooked.store(true, Ordering::Release);
        match intent {
            HookIntent::Quiet | HookIntent::Start | HookIntent::Activity => {}
            HookIntent::Working => {
                if self.waiting.swap(false, Ordering::AcqRel) {
                    out.push(Transition::Working);
                }
            }
            HookIntent::Attention => {
                if !self.waiting.swap(true, Ordering::AcqRel) {
                    out.push(Transition::Attention);
                }
            }
            HookIntent::Finished => {
                self.waiting.store(true, Ordering::Release);
                out.push(Transition::Finished);
            }
        }
        out
    }
}

mod detector;
pub use detector::{AgentDetector, KittyPending, NotificationLimiter};

/// Words that run the command after them.
const RUNNERS: &[&str] = &[
    "sudo",
    "env",
    "command",
    "exec",
    "nohup",
    "time",
    "npx",
    "bunx",
    "pnpx",
    "npm",
    "pnpm",
    "yarn",
    "bun",
    "node",
    "deno",
    "sh",
    "bash",
    "zsh",
    "fish",
    "python",
    "ruby",
    "perl",
    "php",
    "tsx",
    "ts-node",
    "uv",
    "uvx",
    "pipx",
    "cmd",
    "powershell",
    "pwsh",
    "winpty",
    "then",
    "do",
    "else",
    "!",
    "{",
];
/// Subcommands of those runners.
const RUNNER_VERBS: &[&str] = &["exec", "x", "dlx", "run"];

/// Programs people use for much else. An agent registered behind one of them
/// (`ssh box claude`) is not recognised, or every use of it would be that agent.
const NOT_OWN: &[&str] = &[
    "ssh", "mosh", "docker", "podman", "kubectl", "wsl", "git", "make", "just", "cargo", "go",
    "java", "poetry", "brew", "tmux", "screen", "cd", "source", ".", "eval", "xargs", "export",
    "set", "test", "[", "[[", "true", "echo", "printf", "sleep", "clear", "cat", "ls", "vi", "vim",
    "nvim", "nano", "code",
];
const SCRIPTS: &[&str] = &[
    ".js", ".mjs", ".cjs", ".ts", ".py", ".rb", ".pl", ".php", ".sh", ".ps1",
];

/// The first of a line's commands that `find` knows, each as its words.
fn commands<T>(line: &str, find: impl Fn(&[String]) -> Option<T>) -> Option<T> {
    let mut words: Vec<String> = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut previous = ' ';
    for c in line.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => word.push(c),
            None if matches!(c, '\'' | '"') => quote = Some(c),
            // `>&` and `>|` are redirections.
            None if matches!(c, ';' | '&' | '|' | '(' | ')') && previous != '>' => {
                words.push(std::mem::take(&mut word));
                if let Some(found) = find(&words) {
                    return Some(found);
                }
                words.clear();
            }
            None if c.is_whitespace() => words.push(std::mem::take(&mut word)),
            None => word.push(c),
        }
        previous = c;
    }
    words.push(word);
    find(&words)
}

/// The word that tells a registered command from others, and whether it is a
/// script that an interpreter runs.
fn own_program(words: &[String]) -> Option<(String, bool)> {
    let mut rest = words.iter().map(String::as_str);
    let (word, runner) = program_word(&mut rest)?;
    let before = &words[..words.len() - rest.len() - 1];
    let ran = |names: &[&str]| {
        before
            .iter()
            .any(|w| names.contains(&program_name(w).as_str()))
    };
    let lower = word.to_ascii_lowercase();
    let script = runner && SCRIPTS.iter().any(|extension| lower.ends_with(extension));
    // `npm start` and `npm run dev` name a script of whatever project is open,
    // and in `sudo -u me x` the word after the option is not the program.
    if !script && ran(&["npm", "pnpm", "yarn", "bun"]) && !ran(&["exec", "x", "dlx"])
        || ran(&["sudo", "env"]) && before.iter().any(|w| w.starts_with('-'))
    {
        return None;
    }
    if script {
        return Some((word.to_owned(), true));
    }
    let base = program_name(word);
    let program = base.split('@').next().unwrap_or_default();
    let own = !program.is_empty() && !program.starts_with('-') && !NOT_OWN.contains(&program);
    own.then(|| (program.to_owned(), false))
}

/// The agent a typed command line starts: the program of one of its commands,
/// never a word that is only an argument (`cat codex`, `git commit -m claude`).
pub fn command_agent(line: &str, agents: &[KnownAgent]) -> Option<String> {
    commands(line, |words| {
        program_agent(words.iter().map(String::as_str), agents)
    })
}

/// The agent one command runs, from its words: the program itself, or what a
/// runner such as `npx` or `node` starts.
pub fn program_agent<'a>(
    mut words: impl Iterator<Item = &'a str>,
    agents: &[KnownAgent],
) -> Option<String> {
    let (word, runner) = program_word(&mut words)?;
    let base = program_name(word);
    let agent = agents
        .iter()
        .find(|agent| agent.runs(word, &base, runner))
        .or_else(|| agents.iter().find(|agent| agent.is_family_of(&base)))?;
    if agent.id == "freebuff" && !starts_freebuff(&base, words) {
        return None;
    }
    Some(agent.id.clone())
}

/// `freebuff-auth` also lists accounts and shows its own monitor; only its
/// `run` starts Freebuff. Asking for help or the version starts nothing.
fn starts_freebuff<'a>(base: &str, args: impl Iterator<Item = &'a str>) -> bool {
    let mut args = args.filter(|arg| !arg.is_empty());
    (!base.starts_with("freebuff-auth") || args.next() == Some("run"))
        && !args.any(|arg| matches!(arg, "--help" | "-h" | "--version" | "-V"))
}

/// The word that names the program, and whether a runner starts it. `words`
/// is left at the program's arguments.
pub fn program_word<'a>(words: &mut impl Iterator<Item = &'a str>) -> Option<(&'a str, bool)> {
    let mut runner = false;
    for word in words {
        let assignment = word.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.bytes().all(|b| b == b'_' || b.is_ascii_alphanumeric())
        });
        if word.is_empty()
            || assignment
            || runner && word.starts_with('-')
            || runner && word.eq_ignore_ascii_case("/c")
        {
            continue;
        }
        let base = program_name(word);
        // `python3.12` too.
        let plain = base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        if RUNNERS.contains(&base.as_str())
            || plain == "python"
            || runner && RUNNER_VERBS.contains(&base.as_str())
        {
            runner = true;
            continue;
        }
        return Some((word, runner));
    }
    None
}

/// The program's own name: no folder, no launcher extension, lower case.
pub fn program_name(word: &str) -> String {
    let base = word.rsplit(['/', '\\']).next().unwrap_or(word);
    strip_launcher_extension(base).to_ascii_lowercase()
}

fn strip_launcher_extension(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    for extension in LAUNCHER_EXTENSIONS {
        if lower.ends_with(extension) {
            return &name[..name.len() - extension.len()];
        }
    }
    name
}

pub fn is_conemu_command(pt: &[u8]) -> bool {
    let digits = pt.iter().take_while(|c| c.is_ascii_digit()).count();
    digits > 0 && (digits == pt.len() || pt[digits] == b';')
}

pub fn notification(
    kind: NotificationKind,
    title: Option<&[u8]>,
    body: &[u8],
) -> Option<TerminalNotification> {
    let text = |bytes: &[u8], max: usize| clean_text(&String::from_utf8_lossy(bytes), max);
    let title = title.and_then(|title| text(title, MAX_NOTIFY_TITLE));
    let body = text(body, MAX_NOTIFY_BODY);
    match (title, body) {
        (None, None) => None,
        (Some(only), None) => Some(TerminalNotification {
            kind,
            title: None,
            body: only,
        }),
        (title, Some(body)) => Some(TerminalNotification { kind, title, body }),
    }
}

fn kitty_field<'a>(meta: &'a str, key: &str) -> Option<&'a str> {
    meta.split(':')
        .filter_map(|field| field.split_once('='))
        .find_map(|(name, value)| (name == key).then_some(value))
}

fn decode_base64(input: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3);
    let mut bits = 0u32;
    let mut count = 0u8;
    for &byte in input {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(value);
        count += 1;
        if count == 4 {
            out.extend_from_slice(&[(bits >> 16) as u8, (bits >> 8) as u8, bits as u8]);
            bits = 0;
            count = 0;
        }
    }
    match count {
        0 => {}
        2 => out.push((bits >> 4) as u8),
        3 => out.extend_from_slice(&[(bits >> 10) as u8, (bits >> 2) as u8]),
        _ => return None,
    }
    Some(out)
}
#[cfg(test)]
mod tests;
