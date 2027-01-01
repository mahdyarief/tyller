//! The agents of the Usage panel. Each one declares here how it is read and
//! how it keeps its logins apart; the shared code asks for no agent by name.

use super::inventory::{parse_claude_auth, parse_codex_auth};
use super::quota::{self, AccountState, Deps, Hold, Stored};

pub(super) struct Agent {
    /// Also the name of its program.
    pub provider: &'static str,
    pub name: &'static str,
    /// Tells whether it is signed in, without a request to the provider.
    pub auth: Option<Auth>,
    /// Reads the plan and the windows, of `Deps::folder` when that is set.
    pub read: fn(&Deps, u64) -> (Stored, Option<Hold>),
    /// Changes with its login: a `Hold::Cred` ends then.
    pub login_stamp: fn(&Deps) -> Option<String>,
    /// What its own sentences say about the account; any other proves nothing.
    pub states: &'static [(&'static str, AccountState)],
    /// A window with a label covers some models only.
    pub model_windows: bool,
    /// None when it cannot have extra accounts.
    pub accounts: Option<Accounts>,
}

pub(super) struct Auth {
    pub args: &'static [&'static str],
    /// Of the output and the error output.
    pub parse: fn(&str, &str) -> &'static str,
}

/// How a process is told its folder.
pub(super) enum Folder {
    Variable(&'static str),
    /// Goes first, as `option=folder`. A CLI that does not know it any more
    /// ends with an error, so it never uses the default login instead.
    Option(&'static str),
}

/// How an agent keeps the login of an extra account apart.
pub(super) struct Accounts {
    pub folder: Folder,
    /// Always set for an extra account.
    pub fixed: &'static [(&'static str, &'static str)],
    /// The CLI's own folder, from the home folder.
    pub default_dir: &'static str,
    /// The login itself: always the account's own file, never a link.
    pub login_file: &'static str,
    /// What the person types to sign in.
    pub login_command: &'static str,
    /// Variables that sign it in without the folder.
    pub logins: &'static [&'static str],
    /// The same as entries of `hooks_file`.
    pub login_settings: &'static [&'static str],
    /// Shared with the default folder, so that every account can go on with
    /// every conversation. An account without these is not used.
    pub conversations: &'static [&'static str],
    /// Shared when the default folder has them.
    pub settings: &'static [&'static str],
    /// Where Tyller turns its hooks on; it may be written after the link.
    pub hooks_file: &'static str,
    /// Names the folder of the databases, which stay in the default folder.
    pub data_var: Option<&'static str>,
}

pub(super) const CLAUDE_FOLDER: &str = "CLAUDE_CONFIG_DIR";
pub(super) const CODEX_FOLDER: &str = "CODEX_HOME";
pub(super) const CODEX_DATA: &str = "CODEX_SQLITE_HOME";
/// The help of `agy acp` lists it; the other commands take it too.
pub(super) const AGY_FOLDER: &str = "--gemini_dir";
/// Without it the login goes to the keyring, which has one place for all folders.
pub(super) const AGY_LOGIN_IN_FOLDER: (&str, &str) = ("AGY_CLI_FORCE_FILE_TOKEN_STORAGE", "1");

static AGENTS: &[Agent] = &[
    Agent {
        provider: "claude",
        name: "Claude",
        auth: Some(Auth {
            args: &["auth", "status", "--json"],
            parse: |out, _| parse_claude_auth(out),
        }),
        read: quota::fetch_claude,
        login_stamp: quota::claude_cred_stamp,
        states: &[
            (quota::CLAUDE_SIGNED_OUT, AccountState::SignedOut),
            (quota::CLAUDE_EXPIRED, AccountState::Stale),
            (quota::CLAUDE_RATE_LIMITED, AccountState::Throttled),
        ],
        model_windows: true,
        accounts: Some(Accounts {
            folder: Folder::Variable(CLAUDE_FOLDER),
            fixed: &[],
            default_dir: ".claude",
            login_file: ".credentials.json",
            // Its first start also asks for the setup; a worker would wait at that.
            login_command: "claude",
            logins: &[
                "ANTHROPIC_API_KEY",
                "ANTHROPIC_AUTH_TOKEN",
                "ANTHROPIC_BASE_URL",
                "CLAUDE_CODE_OAUTH_TOKEN",
                "CLAUDE_CODE_USE_BEDROCK",
                "CLAUDE_CODE_USE_VERTEX",
            ],
            login_settings: &["apiKeyHelper"],
            conversations: &["projects"],
            settings: &[
                "CLAUDE.md",
                "skills",
                "agents",
                "commands",
                "plugins",
                "rules",
            ],
            hooks_file: "settings.json",
            data_var: None,
        }),
    },
    Agent {
        provider: "codex",
        name: "Codex",
        auth: Some(Auth {
            args: &["login", "status"],
            parse: |out, err| match parse_codex_auth(out) {
                "Unknown" => parse_codex_auth(err),
                auth => auth,
            },
        }),
        read: |deps, now| (quota::fetch_codex(deps, now), None),
        login_stamp: |_| None,
        states: &[
            (quota::CODEX_SIGNED_OUT, AccountState::SignedOut),
            (quota::CODEX_EXPIRED, AccountState::Stale),
            (quota::CODEX_RATE_LIMITED, AccountState::Throttled),
        ],
        model_windows: false,
        accounts: Some(Accounts {
            folder: Folder::Variable(CODEX_FOLDER),
            fixed: &[],
            default_dir: ".codex",
            login_file: "auth.json",
            login_command: "codex login",
            logins: &["OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"],
            login_settings: &[],
            conversations: &["sessions", "archived_sessions", "thread-writer-locks"],
            settings: &[
                "config.toml",
                "AGENTS.md",
                "skills",
                "plugins",
                "prompts",
                "rules",
            ],
            hooks_file: "hooks.json",
            data_var: Some(CODEX_DATA),
        }),
    },
    Agent {
        provider: "agy",
        name: "Antigravity",
        auth: None,
        read: |deps, now| (quota::fetch_agy(deps, now), None),
        login_stamp: |_| None,
        states: &[(quota::AGY_SIGNED_OUT, AccountState::SignedOut)],
        model_windows: true,
        accounts: Some(Accounts {
            folder: Folder::Option(AGY_FOLDER),
            fixed: &[AGY_LOGIN_IN_FOLDER],
            default_dir: ".gemini",
            login_file: "antigravity-cli/antigravity-oauth-token",
            login_command: "agy login",
            logins: &[
                "AGY_ADC_AUTH",
                "AGY_LLM_GATEWAY_URL",
                "GEMINI_API_KEY",
                "GOOGLE_API_KEY",
            ],
            login_settings: &[],
            conversations: &[
                "antigravity-cli/annotations",
                "antigravity-cli/brain",
                "antigravity-cli/conversations",
                "antigravity-cli/implicit",
                "antigravity-cli/media_cas",
                // Also names the projects of the conversations.
                "config",
            ],
            settings: &[
                "AGENTS.md",
                "GEMINI.md",
                "skills",
                "antigravity-cli/conversation_summaries.db",
                "antigravity-cli/settings.json",
                "antigravity-cli/skills",
            ],
            hooks_file: "config/hooks.json",
            data_var: None,
        }),
    },
    Agent {
        provider: "commandcode",
        name: "CommandCode",
        auth: None,
        read: quota::fetch_commandcode,
        login_stamp: quota::commandcode_cred_stamp,
        states: &[
            (quota::COMMANDCODE_SIGNED_OUT, AccountState::SignedOut),
            (quota::COMMANDCODE_REFUSED, AccountState::Stale),
            (quota::COMMANDCODE_RATE_LIMITED, AccountState::Throttled),
        ],
        model_windows: false,
        accounts: None,
    },
    #[cfg(test)]
    fixture::AGENT,
];

pub(super) fn all() -> impl Iterator<Item = &'static Agent> {
    AGENTS.iter()
}

pub(super) fn get(provider: &str) -> Option<&'static Agent> {
    all().find(|agent| agent.provider == provider)
}

/// Links between folders need a permission on Windows, and without them an
/// account would lose its conversations.
pub(super) fn accounts(provider: &str) -> Option<(&'static Agent, &'static Accounts)> {
    let agent = get(provider).filter(|_| cfg!(unix))?;
    Some((agent, agent.accounts.as_ref()?))
}

#[cfg(test)]
mod fixture;
