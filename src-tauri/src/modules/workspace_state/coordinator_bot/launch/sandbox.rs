//! The sandbox of each engine as data. `supervisor.py` and `extra.py` apply it
//! and know no engine. Each profile is pinned by digest like the scripts, and
//! `extra/tests/resolved.json` shows what it becomes: review both together.
use super::*;
use serde::Serialize;

#[derive(Serialize)]
pub(super) struct Sandbox {
    /// `host:port` it may connect to.
    endpoints: &'static [&'static str],
    /// Linked from its own profile folder. None: it gets an empty folder.
    /// An engine with `Mounts` names its login there.
    login: Option<&'static str>,
    /// The verified build may also run without the sandbox.
    pub(super) bare: bool,
    /// Runs beside its program.
    pub(super) helper: Option<Helper>,
    args: Args,
    /// Any of these ends the start.
    refused: &'static [&'static str],
    /// Before the host's arguments, also for the version.
    program: &'static [&'static str],
    /// After the host's arguments, separated by spaces.
    added: &'static str,
    env: &'static [(&'static str, &'static str)],
    /// Its own procfs. None of the host's is visible then.
    private_proc: bool,
    /// Only the link to its own program in place of procfs.
    self_link: bool,
    files: &'static [Settings],
    /// A variable that holds settings, over those that come with the rules.
    config: Option<(&'static str, &'static str)>,
    /// The free models of its public gateway, read by the host.
    catalogue: Option<Catalogue>,
    /// Which models take images: the source in its package and the result.
    images: Option<(&'static str, &'static str)>,
    /// Follows the provider its owner chose, staged by `extra::provider`.
    pub(super) route: bool,
}

/// What the host's arguments must be.
#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Args {
    Exactly(&'static [&'static str]),
    Start(&'static [&'static str]),
    End(&'static [&'static str]),
}

#[derive(Serialize)]
pub(super) struct Helper {
    pub(super) name: &'static str,
    pub(super) digest: &'static str,
}

#[derive(Serialize)]
struct Settings {
    name: &'static str,
    path: &'static str,
    /// Adds to the settings that come with the rules and wins over them.
    over_rules: bool,
    json: &'static str,
}

#[derive(Serialize)]
struct Catalogue {
    host: &'static str,
    path: &'static str,
    prefix: &'static str,
    file: &'static str,
}

impl Sandbox {
    pub(super) fn json(&self) -> String {
        serde_json::to_string(self).expect("static data")
    }
    pub(super) fn matches(&self, digest: &str) -> bool {
        format!("{:x}", Sha256::digest(self.json())) == digest
    }
}

/// Nothing is reachable and only `acp` starts.
const CLOSED: Sandbox = Sandbox {
    endpoints: &[],
    login: None,
    bare: false,
    helper: None,
    args: Args::Exactly(&["acp"]),
    refused: &[],
    program: &[],
    added: "",
    env: &[],
    private_proc: false,
    self_link: false,
    files: &[],
    config: None,
    catalogue: None,
    images: None,
    route: false,
};

// The host builds the whole argument vector, including a validated model.
const PRINT: Args = Args::Start(&["-p", "--disable-slash-commands"]);

pub(super) static CODEX: Sandbox = Sandbox {
    endpoints: &["chatgpt.com:443", "api.openai.com:443"],
    login: Some("auth.json"),
    bare: true,
    helper: Some(Helper {
        name: "codex-code-mode-host",
        digest: "9bfdaf2e6b076332cef23bc463e7546688400a5cb2ea9ccce45d31c0be907012",
    }),
    args: Args::Exactly(&["app-server", "--stdio"]),
    added: "-c web_search=\"disabled\" -c approval_policy=\"never\" \
        -c sandbox_mode=\"read-only\" -c apps._default.enabled=false \
        --disable shell_tool --disable shell_snapshot --disable shell_snapshot_v2 --disable \
        unified_exec --disable hooks --disable plugins --disable apps --disable multi_agent \
        --disable remote_plugin --disable external_agent_memory_import --disable \
        mcp_connection_sharing --disable mcp_lazy_stdio_startup --disable \
        skill_mcp_dependency_install --disable tool_call_mcp_elicitation --disable \
        guardian_approval --disable in_app_browser --disable tool_suggest --disable \
        plugin_sharing --disable code_mode --disable code_mode_only --disable \
        code_mode_only_strict_3p_tools --disable code_mode_tool_search --disable \
        non_prefixed_mcp_tool_names --disable goals --disable image_generation --disable \
        view_image --disable incremental_tools --disable incremental_tools_legacy --disable \
        multi_agent_v2 --disable multi_agent_v2_dynamic_tools --disable multi_agent_mode \
        --disable runtime_agent_instances",
    ..CLOSED
};

pub(super) static CLAUDE: Sandbox = Sandbox {
    endpoints: &["api.anthropic.com:443", "platform.claude.com:443"],
    login: Some(".credentials.json"),
    bare: true,
    args: PRINT,
    refused: &["--continue"],
    env: &[
        ("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1"),
        ("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
        ("DISABLE_AUTOUPDATER", "1"),
        ("DISABLE_ERROR_REPORTING", "1"),
    ],
    ..CLOSED
};

/// Only its built-in public catalogue, never a host profile.
pub(super) static OPENCODE: Sandbox = Sandbox {
    endpoints: &["opencode.ai:443"],
    args: Args::End(&["acp"]),
    env: &[
        ("OPENCODE_DISABLE_AUTOUPDATE", "true"),
        ("OPENCODE_DISABLE_MODELS_FETCH", "true"),
    ],
    private_proc: true,
    files: &[Settings {
        name: "opencode.json",
        path: "/etc/opencode/opencode.json",
        over_rules: true,
        json: r#"{
            "permissions": [
                {"action": "*", "resource": "*", "effect": "deny"},
                {"action": "tyller_*", "resource": "*", "effect": "allow"}
            ],
            "policies": [
                {"action": "tool.use", "resource": "*", "effect": "deny"},
                {"action": "tool.use", "resource": "tyller_*:*", "effect": "allow"},
                {"action": "provider.use", "resource": "*", "effect": "deny"},
                {"action": "provider.use", "resource": "opencode", "effect": "allow"}
            ]
        }"#,
    }],
    ..CLOSED
};

pub(super) static KILO: Sandbox = Sandbox {
    endpoints: &["ai-gateway.kilo.ai:443"],
    added: "--pure",
    private_proc: true,
    config: Some((
        "KILO_CONFIG_CONTENT",
        r#"{
            "permission": {"*": "deny", "tyller_*": "allow"},
            "enabled_providers": ["kilo"]
        }"#,
    )),
    catalogue: Some(Catalogue {
        host: "ai-gateway.kilo.ai",
        path: "/api/v1/models",
        prefix: "kilo/",
        file: "kilo-free.json",
    }),
    ..CLOSED
};

pub(super) static ANTIGRAVITY: Sandbox = Sandbox {
    endpoints: &[
        "daily-cloudcode-pa.googleapis.com:443",
        "oauth2.googleapis.com:443",
    ],
    added: "--process-per-session --disable-telemetry --include-default-customizations=false",
    // Go's os.Executable needs only this to start the private ACP worker.
    self_link: true,
    files: &[Settings {
        name: "settings.json",
        path: "/home/test/.gemini/antigravity-cli/settings.json",
        over_rules: false,
        json: r#"{"permissions": {
            "deny": ["command(*)", "unsandboxed(*)", "read_file(*)", "write_file(*)",
                "read_url(*)", "execute_url(*)"],
            "allow": ["mcp(tyller/*)"]
        }}"#,
    }],
    ..CLOSED
};

pub(super) static COMMANDCODE: Sandbox = Sandbox {
    endpoints: &["api.commandcode.ai:443"],
    args: Args::End(&["acp"]),
    program: &["/bin/pkg/dist/index.mjs"],
    env: &[("NODE_USE_ENV_PROXY", "1")],
    files: &[
        // Image vision is a separate billable call. It stays off in the user
        // settings and its tool is denied below.
        Settings {
            name: "config.json",
            path: "/home/test/.commandcode/config.json",
            over_rules: false,
            json: r#"{"imageVisionEnabled": false, "tasteLearning": false}"#,
        },
        Settings {
            name: "settings.json",
            path: "/home/test/.commandcode/settings.json",
            over_rules: false,
            json: r#"{"tasteLearning": false, "permissions": {
                "defaultMode": "dont-ask",
                "allow": ["mcp__tyller__*"],
                "deny": [
                    "Shell", "PowerShell", "Read", "Edit", "Write", "WebFetch", "WebSearch",
                    "Agent", "run_command", "shell_*", "monitor_*", "task_*", "agent_*",
                    "activate_skill", "ask_user_question", "get_diagnostics", "vision",
                    "artifact_*", "canvas_*", "cron_*", "schedule_wakeup", "todo_write",
                    "plan_review", "enter_plan_mode", "exit_plan_mode", "taste", "*_taste_file"
                ]
            }}"#,
        },
    ],
    images: Some(("dist/cli.mjs", "commandcode-images.json")),
    ..CLOSED
};

pub(super) static OPENCLAUDE: Sandbox = Sandbox {
    endpoints: &[
        "api.anthropic.com:443",
        "platform.claude.com:443",
        "claude.ai:443",
    ],
    args: PRINT,
    refused: &["--continue"],
    program: &["/bin/pkg/dist/cli.mjs"],
    env: &[
        ("NODE_USE_ENV_PROXY", "1"),
        ("DISABLE_AUTOUPDATER", "1"),
        ("DISABLE_ERROR_REPORTING", "1"),
        ("OPENCLAUDE_DISABLE_NONESSENTIAL_TRAFFIC", "1"),
    ],
    route: true,
    ..CLOSED
};
