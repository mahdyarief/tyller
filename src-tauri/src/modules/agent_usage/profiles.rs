//! Extra accounts of an agent on this computer: a name the person typed and a
//! folder of its own for the login.
//!
//! The agent signs in by itself, in a terminal that was opened with this
//! folder. Tyller never reads, copies or moves a login. Outside this file an
//! account is only its reference and name; no folder leaves the host.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

mod login;
mod own_folder;
#[cfg(test)]
mod tests;

pub(crate) use login::{login, next_login, Login};
#[cfg(test)]
pub(crate) use login::{login_in, next_login_in};
pub(super) use own_folder::path as folder;

const FILE: &str = "agent-accounts.json";
const FOLDERS: &str = "agent-accounts";
const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_PER_PROVIDER: usize = 8;
const MAX_LABEL_CHARS: usize = 40;

/// How one agent keeps its login apart. Every agent that can have extra
/// accounts is in `AGENTS`; the others only show their own login.
struct Agent {
    /// Also the name of its program.
    provider: &'static str,
    /// The variable that names its folder.
    home_var: &'static str,
    /// That folder without the variable, from the home folder.
    default_dir: &'static str,
    /// The login itself: always the account's own file, never a link.
    login_file: &'static str,
    /// What the person types to sign in.
    login_command: &'static str,
    /// Variables that sign it in without the folder.
    logins: &'static [&'static str],
    /// Shared with the default folder, so that every account can go on with
    /// every conversation. An account without these is not used.
    conversations: &'static [&'static str],
    /// Shared when the default folder has them.
    settings: &'static [&'static str],
    /// Where Tyller turns its hooks on; it may be written after the link.
    hooks_file: &'static str,
    /// Names the folder of the databases, which stay in the default folder.
    data_var: Option<&'static str>,
}

const AGENTS: &[Agent] = &[CODEX, CLAUDE];

const CLAUDE: Agent = Agent {
    provider: "claude",
    home_var: "CLAUDE_CONFIG_DIR",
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
};

const CODEX: Agent = Agent {
    provider: "codex",
    home_var: "CODEX_HOME",
    default_dir: ".codex",
    login_file: "auth.json",
    login_command: "codex login",
    logins: &["OPENAI_API_KEY", "CODEX_API_KEY", "CODEX_ACCESS_TOKEN"],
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
    data_var: Some("CODEX_SQLITE_HOME"),
};

/// Links between folders need a permission on Windows, and without them an
/// account would lose its conversations.
fn agent(provider: &str) -> Option<&'static Agent> {
    AGENTS
        .iter()
        .find(|agent| cfg!(unix) && agent.provider == provider)
}

pub(super) fn supported(provider: &str) -> bool {
    agent(provider).is_some()
}

pub(super) fn login_command(provider: &str) -> &'static str {
    agent(provider).map_or("", |agent| agent.login_command)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Profile {
    pub reference: String,
    pub provider: String,
    /// What the person calls it. The provider's own name or email is not used.
    pub label: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Profiles {
    accounts: Vec<Profile>,
    /// Provider to the account its next start uses. Without an entry it is the
    /// CLI's own login.
    #[serde(default)]
    next: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum Change {
    Add {
        provider: String,
        label: String,
    },
    Rename {
        account: String,
        label: String,
    },
    /// For the next start; `account` is null for the CLI's own login.
    Select {
        provider: String,
        account: Option<String>,
    },
    /// Only the entry goes. The folder and its login stay on this computer.
    Forget {
        account: String,
    },
    /// Opens a terminal with this account's folder; the person signs in there.
    SignIn {
        account: String,
    },
}

const UNKNOWN: &str = "This account is no longer in the list.";
const UNREADABLE: &str = "The list of accounts could not be read.";
const UNSAVED: &str = "The list of accounts could not be saved.";

impl Profiles {
    /// `dir` is the app's data folder.
    pub(crate) fn load(dir: &Path) -> Result<Self, String> {
        use std::io::Read;
        let file = match std::fs::File::open(dir.join(FILE)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            file => file.map_err(|_| UNREADABLE)?,
        };
        let mut bytes = Vec::new();
        file.take(MAX_FILE_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|_| UNREADABLE)?;
        let mut found: Self = serde_json::from_slice(&bytes).map_err(|_| UNREADABLE)?;
        // A reference becomes the name of a folder.
        found.accounts.retain(|a| is_reference(&a.reference));
        Ok(found)
    }

    fn save(&self, dir: &Path) -> Result<(), String> {
        let bytes = serde_json::to_vec(self).map_err(|_| UNSAVED)?;
        crate::modules::fs::file::write_atomic(&dir.join(FILE), &bytes).map_err(|_| UNSAVED)?;
        Ok(())
    }

    pub(crate) fn get(&self, reference: &str) -> Result<&Profile, String> {
        self.accounts
            .iter()
            .find(|a| a.reference == reference)
            .ok_or_else(|| UNKNOWN.into())
    }

    pub(super) fn of<'a>(&'a self, provider: &'a str) -> impl Iterator<Item = &'a Profile> {
        self.accounts.iter().filter(move |a| a.provider == provider)
    }

    /// The account of the next start; none for the CLI's own login.
    pub(super) fn next(&self, provider: &str) -> Option<&Profile> {
        let reference = self.next.get(provider)?;
        let same = |a: &&Profile| a.reference == *reference && a.provider == provider;
        self.accounts.iter().find(same)
    }

    fn free_label(&self, provider: &str, label: &str, own: &str) -> Result<String, String> {
        let label = label.trim();
        let odd = |c: char| c.is_control() || super::quota::is_direction_char(c);
        if label.is_empty() || label.chars().count() > MAX_LABEL_CHARS || label.chars().any(odd) {
            return Err(format!(
                "Give the account a name of at most {MAX_LABEL_CHARS} characters."
            ));
        }
        let same =
            |a: &Profile| a.reference != own && a.label.to_lowercase() == label.to_lowercase();
        if self.of(provider).any(same) {
            return Err("Another account already has this name.".into());
        }
        Ok(label.to_owned())
    }

    fn apply(&mut self, change: &Change) -> Result<(), String> {
        match change {
            Change::Add { provider, label } => {
                if !supported(provider) {
                    return Err("This agent cannot have extra accounts here.".into());
                }
                if self.of(provider).count() >= MAX_PER_PROVIDER {
                    return Err("This agent already has the most accounts it can have.".into());
                }
                self.accounts.push(Profile {
                    reference: new_reference()?,
                    provider: provider.clone(),
                    label: self.free_label(provider, label, "")?,
                });
            }
            Change::Rename { account, label } => {
                let provider = self.get(account)?.provider.clone();
                let label = self.free_label(&provider, label, account)?;
                for found in &mut self.accounts {
                    if found.reference == *account {
                        found.label.clone_from(&label);
                    }
                }
            }
            Change::Select { provider, account } => match account {
                Some(account) if self.get(account)?.provider == *provider => {
                    self.next.insert(provider.clone(), account.clone());
                }
                Some(_) => return Err(UNKNOWN.into()),
                None => {
                    self.next.remove(provider);
                }
            },
            Change::Forget { account } => {
                self.get(account)?;
                self.accounts.retain(|a| a.reference != *account);
                self.next.retain(|_, next| next != account);
            }
            Change::SignIn { account } => {
                self.get(account)?;
            }
        }
        Ok(())
    }
}

/// Makes one change and saves it.
pub(crate) fn change(dir: &Path, change: &Change) -> Result<(), String> {
    static WRITING: Mutex<()> = Mutex::new(());
    let _guard = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    let mut profiles = Profiles::load(dir)?;
    profiles.apply(change)?;
    if !matches!(change, Change::SignIn { .. }) {
        profiles.save(dir)?;
    }
    if let Change::Forget { account } | Change::SignIn { account } = change {
        // The login behind it is another one from here on, or none.
        super::quota_cache::forget_quotas(account);
    }
    Ok(())
}

fn is_reference(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn new_reference() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| UNSAVED)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}
