//! One path for Tyller's rules and memory into an engine's system instructions.
//! A registry entry names the slot. Without one, or when the slot did not load,
//! they stay in the owner's message.
use super::ChatEngine;
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime},
};

const FAILED: &str = "engine_unavailable";
/// The Limited supervisor mounts the folder here, read-only.
const MOUNT: &str = "/etc/tyller";
const TEXT: &str = "rules.txt";
const LOADED: &str = "loaded";
const AGENT: &str = "tyller";

pub(super) enum Slot {
    /// The engine's own protocol has a field. Its transport fills it.
    Field,
    /// A command line option that reads a file.
    File(&'static str),
    /// A vendor field of the ACP `session/new`, when the engine advertises it.
    Meta(&'static str),
    /// An agent in the inline configuration that this variable holds. The engine
    /// lists it as a session mode. The function gets a reference to the text.
    Agent(&'static str, fn(&str, &str) -> Value),
    /// An option that loads a module. The module reads `rules.txt` next to it,
    /// writes `loaded` once it runs and names there what it did not find.
    Module(&'static str, &'static str),
}

pub(super) struct Instructions {
    text: String,
    slot: Option<&'static Slot>,
    folder: PathBuf,
    /// Full runs the owner's version of the CLI, Limited a verified one.
    full: bool,
    held: bool,
}

impl Instructions {
    /// Call before the process starts. `binary` is set in Full only. The caller
    /// owns the private folder `root`.
    pub fn place(
        engine: ChatEngine,
        text: String,
        root: &Path,
        binary: Option<&Path>,
        cmd: &mut Command,
    ) -> Result<Self, String> {
        let mut it = Self {
            text,
            slot: engine.entry().and_then(|e| e.instructions),
            folder: root.join("rules"),
            full: binary.is_some(),
            held: false,
        };
        let seen = if it.full {
            it.folder.clone()
        } else {
            MOUNT.into()
        };
        match it.slot {
            Some(Slot::File(option)) if binary.is_none_or(|b| reads(b, option)) => {
                it.write(TEXT, &it.text, true)?;
                cmd.arg(option).arg(seen.join(TEXT));
                it.held = true;
            }
            // The owner's own inline configuration is never replaced.
            Some(Slot::Agent(name, config)) if !it.full || std::env::var_os(name).is_none() => {
                it.write(TEXT, &it.text, true)?;
                let file = format!("{{file:{}}}", seen.join(TEXT).display());
                let config = config(AGENT, &file).to_string();
                if it.full {
                    cmd.env(name, config);
                } else {
                    it.write("config.json", &config, false)?;
                }
            }
            Some(Slot::Module(option, source)) => {
                it.write(TEXT, &it.text, true)?;
                it.write("rules.mjs", source, false)?;
                cmd.arg(option).arg(seen.join("rules.mjs"));
            }
            _ => {}
        }
        Ok(it)
    }

    fn write(&self, name: &str, text: &str, first: bool) -> Result<(), String> {
        if first {
            std::fs::create_dir(&self.folder).map_err(|_| FAILED)?;
        }
        std::fs::write(self.folder.join(name), text).map_err(|_| FAILED.into())
    }

    /// The `_meta` of `session/new`, from the reply to `initialize`.
    pub fn meta(&mut self, r: &Value) -> Option<Value> {
        let Some(Slot::Meta(vendor)) = self.slot else {
            return None;
        };
        self.held = r["agentCapabilities"]["_meta"][vendor]["systemPrompt"]["append"] == true;
        self.held
            .then(|| json!({*vendor:{"systemPrompt":{"append":self.text}}}))
    }

    /// The session mode to select, when the engine read our configuration.
    pub fn agent(&self, r: &Value) -> Option<&'static str> {
        let listed = |o: &Value| o["value"] == AGENT;
        (matches!(self.slot, Some(Slot::Agent(..)))
            && mode(r)?["options"].as_array()?.iter().any(listed))
        .then_some(AGENT)
    }

    pub fn selected(&mut self, r: &Value) {
        self.held = mode(r).is_some_and(|m| m["currentValue"] == AGENT);
    }

    fn loaded(&self) -> bool {
        // The Limited mount is read-only, so there the module cannot answer.
        self.held
            || matches!(self.slot, Some(Slot::Module(..)))
                && (!self.full || self.folder.join(LOADED).is_file())
    }

    /// The owner's words alone when the engine holds the rules.
    pub fn message(&self, user: &str) -> String {
        if self.loaded() {
            return user.to_owned();
        }
        log::warn!("The engine has no slot for the rules, they go into the message");
        json!({"context":self.text,"user":user}).to_string()
    }

    /// What the module did not find in the engine's prompt, after a turn.
    pub fn missing(&self) -> Option<String> {
        std::fs::read_to_string(self.folder.join(LOADED))
            .ok()
            .filter(|names| !names.is_empty())
    }
}

fn mode(r: &Value) -> Option<&Value> {
    r["configOptions"]
        .as_array()?
        .iter()
        .find(|row| row["id"] == "mode")
}

/// A version without the option refuses its name. One that has it complains about
/// the missing file. Neither gets a prompt, so no turn starts.
fn reads(binary: &Path, option: &str) -> bool {
    type Known = (PathBuf, SystemTime, bool);
    static KNOWN: std::sync::Mutex<Vec<Known>> = std::sync::Mutex::new(vec![]);
    let Ok(at) = binary.metadata().and_then(|m| m.modified()) else {
        return false;
    };
    let Ok(mut known) = KNOWN.lock() else {
        return false;
    };
    if let Some(row) = known.iter().find(|k| k.0 == binary && k.1 == at) {
        return row.2;
    }
    let found = ask(binary, option).unwrap_or(false);
    known.retain(|k| k.0 != binary);
    known.push((binary.to_owned(), at, found));
    found
}

fn ask(binary: &Path, option: &str) -> std::io::Result<bool> {
    const MISSING: &str = "/tyller-no-such-file";
    let mut out = tempfile::tempfile()?;
    let mut cmd = Command::new(binary);
    cmd.args(["-p", option, MISSING])
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(out.try_clone()?)
        .stderr(out.try_clone()?);
    if let Some(path) = crate::modules::lsp::cached_path() {
        cmd.env("PATH", path);
    }
    let mut child = cmd.spawn()?;
    let end = Instant::now() + Duration::from_secs(10);
    while child.try_wait()?.is_none() {
        if Instant::now() >= end {
            child.kill()?;
            child.wait()?;
            return Ok(false);
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    use std::io::{Read, Seek};
    let mut text = String::new();
    out.rewind()?;
    out.take(4096).read_to_string(&mut text)?;
    Ok(text.contains(MISSING))
}
