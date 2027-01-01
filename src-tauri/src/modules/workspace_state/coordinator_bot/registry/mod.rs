//! A journal identity is data. Only a compiled entry can turn one into a launcher.
use super::*;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, specta::Type)]
#[specta(transparent)]
pub struct ChatEngine(#[specta(type = String)] [u8; 64]);

impl ChatEngine {
    const fn new(id: &str) -> Self {
        let mut bytes = [0; 64];
        let mut i = 0;
        while i < id.len() {
            bytes[i] = id.as_bytes()[i];
            i += 1;
        }
        Self(bytes)
    }

    pub fn id(&self) -> &str {
        std::str::from_utf8(&self.0)
            .expect("ASCII agent id")
            .trim_end_matches('\0')
    }

    pub(super) fn entry(self) -> Option<&'static Entry> {
        entries().find(|entry| entry.id == self)
    }

    pub(super) fn historical<'de, D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let id = String::deserialize(d)?;
        if !tyller_state::settings::valid_agent_id(&id) {
            return Err(serde::de::Error::custom("invalid agent"));
        }
        Ok(Self::new(&id))
    }

    #[allow(non_upper_case_globals)]
    pub const Kilo: Self = Self::new("kilo");
    #[allow(non_upper_case_globals)]
    pub const Antigravity: Self = Self::new("antigravity");
    #[allow(non_upper_case_globals)]
    pub const CommandCode: Self = Self::new("commandcode");
    #[allow(non_upper_case_globals)]
    pub const OpenClaude: Self = Self::new("openclaude");
    #[allow(non_upper_case_globals)]
    pub const Codex: Self = Self::new("codex");
    #[allow(non_upper_case_globals)]
    pub const OpenCode: Self = Self::new("opencode");
    #[allow(non_upper_case_globals)]
    pub const Claude: Self = Self::new("claude");
}

impl Serialize for ChatEngine {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(self.id())
    }
}
impl<'de> Deserialize<'de> for ChatEngine {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        Self::historical(d)?
            .entry()
            .map(|e| e.id)
            .ok_or_else(|| serde::de::Error::custom("unregistered agent"))
    }
}

/// The engine, its prepared command, one model to look at and Full access.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
type ModelProbe =
    fn(ChatEngine, std::process::Command, Option<String>, bool) -> Result<Vec<ChatModel>, String>;

/// A CLI that sends every turn to the provider its owner chose there.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) struct Route {
    /// The engine's name with that provider. The argument is Full access.
    pub label: fn(bool) -> String,
    pub model: fn() -> Result<Option<ChatModel>, ()>,
}

pub(super) struct Entry {
    pub id: ChatEngine,
    pub label: &'static str,
    /// Its command, looked up on the PATH in Full.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub program: &'static str,
    /// How it takes Tyller's rules. None: in the owner's message.
    #[cfg(unix)]
    pub instructions: Option<&'static instructions::Slot>,
    /// It can start with an empty tool list and end the turn on any tool use.
    pub isolated: bool,
    /// The host checks an effort before the turn. The rest check it in their handshake.
    pub checks_effort: bool,
    pub images: bool,
    pub model_id: fn(&str) -> bool,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub route: Option<&'static Route>,
    pub available: fn() -> bool,
    catalog: fn(ChatEngine) -> Result<(models::Key, models::Discover), String>,
    pub adapter: fn(engine::Request) -> Result<Box<dyn engine::Stream>, String>,
    pub resume: bool,
    pub tools: bool,
    pub stream: bool,
    // Equal destinations permit model changes without a context handover.
    pub destination: &'static str,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub profile: Option<&'static launch::Spec>,
    /// Hands its adapter the launcher. None: the adapter asks for one itself.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub launcher: Option<fn(launch::Provider)>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub discover: ModelProbe,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub full: fn(full::Launch) -> Result<Box<dyn engine::Stream>, String>,
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    pub acp: Option<&'static acp::Traits>,
    #[cfg(unix)]
    pub failure: fn(&serde_json::Value) -> String,
}

pub(super) const DEFAULT: ChatEngine = ChatEngine::Codex;
macro_rules! acp_entry {
    ($name:ident, $label:literal, $id:literal, $program:literal, $module:ident, $model:ident, $spec:expr) => {
        Entry {
            id: ChatEngine::$name,
            label: $label,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            program: $program,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            instructions: Some(&acp::$module::SLOT),
            #[cfg(all(unix, not(all(target_os = "linux", target_arch = "x86_64"))))]
            instructions: None,
            isolated: false,
            checks_effort: false,
            images: true,
            model_id: models::$model,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            route: None,
            catalog: models::native,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            available: || launch::extra::available(ChatEngine::$name),
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            available: || false,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            adapter: |r| acp::start_for(ChatEngine::$name, r),
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            adapter: |_| Err("engine_unavailable".into()),
            resume: false,
            tools: true,
            stream: true,
            destination: $id,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            profile: Some(&$spec),
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            launcher: None,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            discover: acp::probe,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            full: acp::full,
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            acp: Some(&acp::$module::TRAITS),
            #[cfg(unix)]
            failure: acp_failure,
        }
    };
}
static ENTRIES: &[Entry] = &[
    Entry {
        id: ChatEngine::Codex,
        label: "Codex",
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        program: "codex",
        #[cfg(unix)]
        instructions: Some(&instructions::Slot::Field),
        isolated: true,
        checks_effort: false,
        images: true,
        model_id: models::safe,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        route: None,
        catalog: models::native,
        available: || codex::Codex.available(),
        adapter: |r| engine::native(&codex::Codex, r),
        resume: false,
        tools: true,
        stream: true,
        destination: "codex",
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        profile: Some(&launch::CODEX),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        launcher: Some(|l| drop(codex::LAUNCHER.set(Box::new(l)))),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        discover: |_, cmd, _, _| models::codex(cmd),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        full: codex::full,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        acp: None,
        #[cfg(unix)]
        failure: codex_failure,
    },
    Entry {
        id: ChatEngine::Claude,
        label: "Claude Code",
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        program: "claude",
        #[cfg(unix)]
        instructions: Some(&claude::process::SLOT),
        isolated: true,
        checks_effort: true,
        images: true,
        model_id: models::safe,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        route: None,
        catalog: models::native,
        available: || claude::Claude.available(),
        adapter: |r| engine::native(&claude::Claude, r),
        resume: true,
        tools: true,
        stream: true,
        destination: "claude",
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        profile: Some(&launch::CLAUDE),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        launcher: Some(|l| drop(claude::LAUNCHER.set(Box::new(l)))),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        discover: |_, cmd, _, _| models::claude(cmd),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        full: claude::process::full,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        acp: None,
        #[cfg(unix)]
        failure: claude_failure,
    },
    acp_entry!(
        OpenCode,
        "OpenCode",
        "opencode",
        "opencode",
        opencode,
        opencode_id,
        launch::OPENCODE
    ),
    acp_entry!(
        Kilo,
        "Kilo Code",
        "kilo",
        "kilo",
        kilo,
        kilo_id,
        launch::extra::KILO
    ),
    acp_entry!(
        Antigravity,
        "Antigravity (agy)",
        "antigravity",
        "agy",
        antigravity,
        safe,
        launch::extra::ANTIGRAVITY
    ),
    acp_entry!(
        CommandCode,
        "CommandCode",
        "commandcode",
        "commandcode",
        commandcode,
        commandcode_id,
        launch::extra::COMMANDCODE
    ),
    Entry {
        id: ChatEngine::OpenClaude,
        label: "OpenClaude",
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        program: "openclaude",
        #[cfg(unix)]
        instructions: Some(&claude::process::SLOT),
        isolated: true,
        checks_effort: true,
        images: true,
        model_id: models::routed_id,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        route: Some(&launch::extra::provider::ROUTE),
        catalog: models::native,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        available: || launch::extra::available(ChatEngine::OpenClaude),
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        available: || false,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        adapter: launch::extra::provider::start,
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        adapter: |_| Err("engine_unavailable".into()),
        resume: false,
        tools: true,
        stream: true,
        destination: "openclaude",
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        profile: Some(&launch::extra::OPENCLAUDE),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        launcher: None,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        discover: |_, cmd, _, _| models::openclaude(cmd),
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        full: claude::process::full,
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        acp: None,
        #[cfg(unix)]
        failure: claude_failure,
    },
    #[cfg(test)]
    fixture::ENTRY,
];

pub(super) fn entries() -> impl Iterator<Item = &'static Entry> {
    ENTRIES.iter()
}

#[cfg(test)]
pub(super) mod fixture;
pub(super) mod models;

#[cfg(unix)]
fn acp_failure(error: &serde_json::Value) -> String {
    // Some providers wrap HTTP failures in JSON-RPC internal errors.
    // Never return the provider's message or data to the UI.
    let sources = [error, &error["data"]];
    let status = |code: i64, text: &str| {
        sources.iter().any(|v| {
            ["code", "status", "statusCode"].iter().any(|key| {
                let value = &v[*key];
                value == code || value == text
            }) || code != 401
                && v["message"].as_str().is_some_and(|m| {
                    m.split(|c: char| !c.is_ascii_alphanumeric())
                        .any(|part| part == text)
                })
        })
    };
    if status(401, "401") || error["code"] == -32000 {
        "login_required"
    } else if status(429, "429") {
        "quota_exhausted"
    } else if status(403, "403")
        && sources.iter().any(|v| {
            v["message"].as_str().is_some_and(|m| {
                let m = m.to_ascii_lowercase();
                m.contains("model_not_in_plan")
                    || m.contains("model")
                        && (m.contains("not available") || m.contains("unavailable"))
            })
        })
    {
        "model_unavailable"
    } else {
        "engine_failed"
    }
    .into()
}

#[cfg(unix)]
fn codex_failure(error: &serde_json::Value) -> String {
    if super::effort::rejected(error) {
        return super::effort::REFUSED.into();
    }
    let info = &error["codexErrorInfo"];
    match (error["code"].as_i64(), info.as_str()) {
        (_, Some("networkError" | "httpConnectionFailed" | "responseStreamConnectionFailed")) => {
            "network_unavailable"
        }
        (_, Some("modelNotFound" | "modelUnavailable" | "unsupportedModel")) => "model_unavailable",
        (Some(429), _) | (_, Some("usageLimitExceeded")) => "quota_exhausted",
        (Some(401), _) | (_, Some("unauthorized")) => "login_required",
        _ => "engine_failed",
    }
    .into()
}

#[cfg(unix)]
fn claude_failure(v: &serde_json::Value) -> String {
    if super::effort::rejected(v) {
        return super::effort::REFUSED.into();
    }
    let error = &v["error"];
    match error.as_str().or_else(|| error["type"].as_str()) {
        Some("model_not_found" | "model_unavailable" | "invalid_model" | "unsupported_model") => {
            "model_unavailable"
        }
        Some("authentication_failed" | "authentication_error" | "unauthorized") => "login_required",
        Some("rate_limit" | "rate_limit_error" | "billing_error" | "quota_exhausted") => {
            "quota_exhausted"
        }
        _ => "engine_failed",
    }
    .into()
}

// A turn has no total limit. Its end or Stop revokes the grant, so this only
// bounds a grant that was never revoked.
pub(super) const GRANT_LIFE: std::time::Duration = std::time::Duration::from_secs(7 * 86400);

#[allow(clippy::too_many_arguments)]
/// What a review of one task may call. The grant also checks the arguments.
const REVIEW: [&str; 7] = [
    "request_status",
    "task_list",
    "agent_status",
    "task_update",
    "task_send",
    "agent_spawn",
    "agent_assign",
];

pub(super) fn bridge(
    app: &AppHandle,
    key: &TurnKey,
    entry: &Entry,
    enabled: bool,
    automatic: bool,
    #[cfg_attr(not(unix), allow(unused_variables))] (review, about): grant::Bound,
    memory: bool,
) -> Result<Option<grant::LaunchProof>, String> {
    if review.is_some() && !enabled {
        return Err("engine_grant_failed".into());
    }
    if !enabled && (!memory || automatic) {
        return if automatic {
            Err("engine_grant_failed".into())
        } else {
            Ok(None)
        };
    }
    if !entry.tools {
        return Err("engine_grant_failed".into());
    }
    grant::issue(
        app,
        grant::Grant {
            key: key.clone(),
            tools: policy::tools()
                .filter(|n| {
                    if review.is_some() {
                        return REVIEW.contains(n);
                    }
                    if tyller_control_protocol::bot::MEMORY.contains(n) {
                        memory
                    } else {
                        enabled
                    }
                })
                .map(grant::ReadTool::parse)
                .collect::<Result<_, _>>()
                .map_err(|_| "engine_tool_mismatch")?,
            #[cfg(unix)]
            review,
            #[cfg(unix)]
            about,
            expires: std::time::Instant::now() + GRANT_LIFE,
        },
    )
    .map(Some)
    .map_err(|_| "engine_grant_failed".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(unix)]
    fn claude_rejects_removed_models_without_exposing_provider_details() {
        for error in [
            serde_json::json!("invalid_model"),
            serde_json::json!({"type":"model_not_found","message":"private"}),
        ] {
            assert_eq!(
                super::claude_failure(&serde_json::json!({"error":error})),
                "model_unavailable"
            );
        }
    }

    #[test]
    fn every_local_command_has_a_host_grant() {
        for tool in tyller_control_protocol::bot::TOOLS {
            assert!(grant::ReadTool::parse(tool).is_ok(), "unknown tool {tool}");
        }
        assert!(REVIEW
            .iter()
            .all(|tool| policy::tools().any(|n| n == *tool)));
        assert!(grant::ReadTool::parse("unknown").is_err());
    }

    #[test]
    fn legacy_and_unknown_journal_ids_roundtrip_but_only_registered_commands_decode() {
        for id in ["codex", "claude", "former-agent"] {
            let value = serde_json::json!({
                "version":1,"seq":1,"timestampMs":0,"revision":1,
                "turn":null,"request":null,"source":"host","engine":id,"model":null,
                "item":{"kind":"engineChanged","generation":2}
            });
            let r: ChatRecord = serde_json::from_value(value.clone()).unwrap();
            assert_eq!(serde_json::to_value(&r).unwrap(), value);
            assert_eq!(r.engine.entry().is_some(), id != "former-agent");
            let action = serde_json::json!({"kind":"selectEngine","engine":id,"generation":1});
            assert_eq!(
                serde_json::from_value::<ChatAction>(action).is_ok(),
                id != "former-agent"
            );
        }
        for e in entries() {
            assert!(tyller_state::settings::valid_agent_id(e.id.id()));
            assert_eq!(entries().filter(|other| other.id == e.id).count(), 1);
        }
    }
}
