//! Marks the folder of a Space as trusted for the agent Tyller is about to
//! start there, so that it does not wait for an answer nobody sees.
//!
//! The files belong to the agents and also hold account data: only one mark is
//! set, every other byte stays, and no content reaches a log. On any doubt
//! nothing changes and the agent asks as it does without Tyller.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::value::RawValue;

use super::{file_stem, workers::of_program};

const LOCK_WAIT: Duration = Duration::from_secs(1);

/// The folder a variable names.
type Folders<'a> = &'a dyn Fn(&str) -> Option<PathBuf>;

/// Where an agent keeps its trusted folders.
pub(crate) struct Trust {
    /// From the home folder and the variables it will get.
    file: fn(PathBuf, Folders) -> Result<PathBuf, &'static str>,
    /// The text of the file with this folder marked.
    /// `None`: not the expected shape. `Some(None)`: the folder is already trusted.
    mark: fn(&str, &str) -> Option<Option<String>>,
}

pub(super) const PROJECTS: Trust = Trust {
    file: |home, dir| {
        let own = dir("CLAUDE_CONFIG_DIR");
        if own.as_ref().is_some_and(|own| !own.is_absolute()) {
            return Err("the config folder is relative");
        }
        let config = own
            .clone()
            .unwrap_or_else(|| home.join(".claude"))
            .join(".config.json");
        Ok(if config.exists() {
            config
        } else {
            own.unwrap_or(home).join(".claude.json")
        })
    },
    mark: mark_project,
};

pub(super) const WORKSPACES: Trust = Trust {
    file: |home, _| Ok(home.join(".gemini/antigravity-cli/settings.json")),
    mark: mark_workspace,
};

/// Call only for a start the person approved or allowed, with the root of its
/// Space. `env` reads the environment the agent will get.
pub(crate) fn trust_folder<'a>(
    program: &str,
    root: &Path,
    env: impl Fn(&str) -> Option<&'a OsStr>,
) {
    if let Err(reason) = trust(program, root, env, LOCK_WAIT) {
        log::info!("trust not set: {reason}");
    }
}

fn trust_of(program: &str) -> Option<&'static Trust> {
    of_program(&file_stem(program))?.trust.as_ref()
}

/// Whether `folder`, a real path, is or holds this home.
fn holds(folder: &Path, home: &Path) -> Result<bool, &'static str> {
    Ok(home
        .canonicalize()
        .map_err(|_| "no home folder")?
        .starts_with(folder))
}

/// The person is asked in the agent's own tab: Tyller marks folders for this
/// program, but never one that is or holds the home folder.
pub(crate) fn asks_for_home(program: &str, root: &Path) -> bool {
    !cfg!(windows)
        && trust_of(program).is_some()
        && root.canonicalize().is_ok_and(|root| {
            dirs::home_dir().is_some_and(|home| holds(&root, &home).unwrap_or(false))
        })
}

/// True when the file was changed.
fn trust<'a>(
    program: &str,
    root: &Path,
    env: impl Fn(&str) -> Option<&'a OsStr>,
    wait: Duration,
) -> Result<bool, &'static str> {
    let Some(trust) = trust_of(program) else {
        return Ok(false);
    };
    // How these programs write a Windows path in their file is not verified.
    if cfg!(windows) {
        return Err("not on Windows");
    }
    let dir = |name: &str| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let home = dir("HOME")
        .filter(|home| home.is_absolute())
        .ok_or("no home folder")?;
    let root = root.canonicalize().map_err(|_| "no folder")?;
    // Trust also covers what is below, so a folder that holds a home is too wide.
    for home in [Some(home.clone()), dirs::home_dir()].into_iter().flatten() {
        if holds(&root, &home)? {
            return Err("the folder is or holds the home folder");
        }
    }
    let folder = root.to_str().ok_or("the folder name is not text")?;
    let file = (trust.file)(home, &dir)?;
    if !file.is_file() {
        return Err("no file");
    }
    let _lock = Lock::take(&file, wait)?;
    // The file a link points to, so that the link stays.
    let file = file.canonicalize().map_err(|_| "no file")?;
    if std::fs::metadata(&file)
        .map_err(|_| "no file")?
        .permissions()
        .readonly()
    {
        return Err("the file is read-only");
    }
    let text = std::fs::read_to_string(&file).map_err(|_| "the file is not readable")?;
    let Some(marked) = (trust.mark)(&text, folder).ok_or("the file has another shape")? else {
        return Ok(false);
    };
    crate::modules::mcp_config::write_atomic(&file, marked.as_bytes())
        .map_err(|_| "the file could not be written")?;
    Ok(true)
}

/// The folder `<file>.lock`, as Claude and Orca use it.
struct Lock(PathBuf);

impl Lock {
    fn take(file: &Path, wait: Duration) -> Result<Self, &'static str> {
        let mut path = file.as_os_str().to_owned();
        path.push(".lock");
        let path = PathBuf::from(path);
        let end = Instant::now() + wait;
        loop {
            match std::fs::create_dir(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                    return Err("the lock could not be made");
                }
                Err(_) if Instant::now() >= end => return Err("the file is locked"),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir(&self.0);
    }
}

/// Claude stores `false` for every folder it was opened in, so that is no refusal.
fn mark_project(text: &str, folder: &str) -> Option<Option<String>> {
    const KEY: &str = "hasTrustDialogAccepted";
    let key = serde_json::to_string(folder).ok()?;
    let top = object(text)?;
    let Some(projects) = top.get("projects") else {
        let item = format!(r#""projects":{{{key}:{{"{KEY}":true}}}}"#);
        return Some(Some(insert(text, text, &item, top.is_empty())));
    };
    let folders = object(projects.get())?;
    let Some(project) = folders.get(folder) else {
        let item = format!(r#"{key}:{{"{KEY}":true}}"#);
        return Some(Some(insert(
            text,
            projects.get(),
            &item,
            folders.is_empty(),
        )));
    };
    let fields = object(project.get())?;
    if let Some(mark) = fields.get(KEY) {
        return match mark.get() {
            "true" => Some(None),
            "false" => {
                let start = offset(text, mark.get());
                Some(Some(format!(
                    "{}true{}",
                    &text[..start],
                    &text[start + "false".len()..]
                )))
            }
            _ => None,
        };
    }
    let item = format!(r#""{KEY}":true"#);
    Some(Some(insert(text, project.get(), &item, fields.is_empty())))
}

fn mark_workspace(text: &str, folder: &str) -> Option<Option<String>> {
    let key = serde_json::to_string(folder).ok()?;
    let top = object(text)?;
    let Some(list) = top.get("trustedWorkspaces") else {
        let item = format!(r#""trustedWorkspaces":[{key}]"#);
        return Some(Some(insert(text, text, &item, top.is_empty())));
    };
    let folders: Vec<String> = serde_json::from_str(list.get()).ok()?;
    if folders.iter().any(|known| known == folder) {
        return Some(None);
    }
    Some(Some(insert(text, list.get(), &key, folders.is_empty())))
}

fn object(text: &str) -> Option<BTreeMap<String, &RawValue>> {
    serde_json::from_str(text).ok()
}

/// Where `part`, a slice of `text`, starts.
fn offset(text: &str, part: &str) -> usize {
    part.as_ptr() as usize - text.as_ptr() as usize
}

/// Puts `item` first in `part`, an object or list that is a slice of `text`.
/// Writing the parsed JSON again would reorder keys and could round numbers.
fn insert(text: &str, part: &str, item: &str, empty: bool) -> String {
    let open = offset(text, part) + part.len() - part.trim_start().len() + 1;
    let comma = if empty { "" } else { "," };
    format!("{}{item}{comma}{}", &text[..open], &text[open..])
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::{symlink, PermissionsExt};

    use serde_json::{json, Value};

    use super::*;

    struct Rig {
        _dir: tempfile::TempDir,
        home: PathBuf,
        root: PathBuf,
        config: Option<PathBuf>,
    }

    impl Rig {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = dir.path().canonicalize().unwrap();
            let (home, root) = (base.join("home"), base.join("home/work/a \"b\""));
            std::fs::create_dir_all(&root).unwrap();
            std::fs::create_dir_all(home.join(".gemini/antigravity-cli")).unwrap();
            Self {
                _dir: dir,
                home,
                root,
                config: None,
            }
        }

        fn run_in(&self, program: &str, root: &Path) -> Result<bool, &'static str> {
            let env = |name: &str| match name {
                "HOME" => Some(self.home.as_os_str()),
                "CLAUDE_CONFIG_DIR" => self.config.as_deref().map(Path::as_os_str),
                _ => None,
            };
            trust(program, root, env, Duration::from_millis(60))
        }

        fn run(&self, program: &str) -> Result<bool, &'static str> {
            self.run_in(program, &self.root)
        }

        fn claude(&self) -> PathBuf {
            self.home.join(".claude.json")
        }

        fn agy(&self) -> PathBuf {
            self.home.join(".gemini/antigravity-cli/settings.json")
        }

        fn trusted(&self, file: &Path) -> Value {
            read(file)["projects"][self.root.to_str().unwrap()]["hasTrustDialogAccepted"].clone()
        }
    }

    fn read(file: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap()
    }

    #[test]
    fn claude_gets_one_key_and_every_other_byte_stays() {
        let rig = Rig::new();
        let key = serde_json::to_string(rig.root.to_str().unwrap()).unwrap();
        let old = "\n{\n  \"z\": 0.30000000000000004,\n  \"projects\": {\n    \"/other\": {\"hasTrustDialogAccepted\": false}\n  },\n  \"a\": 123456789012345678901234567890\n}\n";
        std::fs::write(rig.claude(), old).unwrap();
        std::fs::set_permissions(rig.claude(), std::fs::Permissions::from_mode(0o640)).unwrap();
        assert_eq!(rig.run("/usr/bin/claude"), Ok(true));
        let new = std::fs::read_to_string(rig.claude()).unwrap();
        let added = format!("{key}:{{\"hasTrustDialogAccepted\":true}},");
        assert_eq!(new.replacen(&added, "", 1), old);
        assert_eq!(rig.trusted(&rig.claude()), true);
        let mode = std::fs::metadata(rig.claude())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o640);
        // Neither the lock nor a temporary file stays.
        assert_eq!(std::fs::read_dir(&rig.home).unwrap().count(), 3);
        assert_eq!(rig.run("claude"), Ok(false));
        assert_eq!(std::fs::read_to_string(rig.claude()).unwrap(), new);
    }

    #[test]
    fn every_known_shape_becomes_valid_json_with_the_mark() {
        let rig = Rig::new();
        let folder = rig.root.to_str().unwrap();
        for old in [
            json!({}),
            json!({"a": 1}),
            json!({"projects": {}}),
            json!({"projects": {folder: {}}}),
            json!({"projects": {folder: {"allowedTools": ["x"]}}}),
        ] {
            std::fs::write(rig.claude(), old.to_string()).unwrap();
            assert_eq!(rig.run("claude"), Ok(true), "{old}");
            let mut want = old;
            want["projects"][folder]["hasTrustDialogAccepted"] = json!(true);
            assert_eq!(read(&rig.claude()), want);
        }
        for old in [
            json!({}),
            json!({"model": "m"}),
            json!({"trustedWorkspaces": []}),
            json!({"trustedWorkspaces": ["/other"], "model": "m"}),
        ] {
            std::fs::write(rig.agy(), old.to_string()).unwrap();
            assert_eq!(rig.run("agy"), Ok(true), "{old}");
            let mut want = old;
            let mut folders = vec![json!(folder)];
            folders.extend(
                want["trustedWorkspaces"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default(),
            );
            want["trustedWorkspaces"] = json!(folders);
            assert_eq!(read(&rig.agy()), want);
            assert_eq!(rig.run("agy"), Ok(false));
        }
    }

    #[test]
    fn a_stored_false_becomes_true_and_every_other_byte_stays() {
        let rig = Rig::new();
        let key = serde_json::to_string(rig.root.to_str().unwrap()).unwrap();
        let file = |mark: &str| {
            format!(
                "{{\n  \"z\": false,\n  \"projects\": {{\n    \"/other\": {{\"hasTrustDialogAccepted\": false}},\n    \
                 {key}: {{\"b\": false, \"hasTrustDialogAccepted\" : {mark} , \"a\": 0.30000000000000004}}\n  }}\n}}\n"
            )
        };
        std::fs::write(rig.claude(), file("false")).unwrap();
        assert_eq!(rig.run("claude"), Ok(true));
        assert_eq!(std::fs::read_to_string(rig.claude()).unwrap(), file("true"));
        assert_eq!(rig.run("claude"), Ok(false));
        for other in ["null", "0", "\"false\"", "[]", "{}"] {
            std::fs::write(rig.claude(), file(other)).unwrap();
            assert_eq!(
                rig.run("claude"),
                Err("the file has another shape"),
                "{other}"
            );
            assert_eq!(std::fs::read_to_string(rig.claude()).unwrap(), file(other));
        }
    }

    #[test]
    fn a_doubtful_file_stays_as_it_is() {
        let rig = Rig::new();
        let folder = rig.root.to_str().unwrap();
        let shape = Err("the file has another shape");
        for (program, file, old, want) in [
            ("claude", rig.claude(), "", shape),
            ("claude", rig.claude(), "{\"projects\": {", shape),
            ("claude", rig.claude(), "[]", shape),
            ("claude", rig.claude(), "{\"projects\": []}", shape),
            ("agy", rig.agy(), "// note\n{}", shape),
            ("agy", rig.agy(), "{\"trustedWorkspaces\": {}}", shape),
            ("agy", rig.agy(), "{\"trustedWorkspaces\": [1]}", shape),
        ] {
            std::fs::write(&file, old).unwrap();
            assert_eq!(rig.run(program), want, "{old}");
            assert_eq!(std::fs::read_to_string(&file).unwrap(), old);
        }
        let entry = json!({"projects": {folder: null}}).to_string();
        std::fs::write(rig.claude(), &entry).unwrap();
        assert_eq!(rig.run("claude"), shape);
        assert_eq!(std::fs::read_to_string(rig.claude()).unwrap(), entry);
    }

    #[test]
    fn a_missing_locked_or_read_only_file_is_left_alone() {
        let rig = Rig::new();
        assert_eq!(rig.run("claude"), Err("no file"));
        assert_eq!(rig.run("agy"), Err("no file"));
        assert!(!rig.claude().exists() && !rig.agy().exists());

        std::fs::write(rig.claude(), "{}").unwrap();
        let lock = rig.home.join(".claude.json.lock");
        std::fs::create_dir(&lock).unwrap();
        assert_eq!(rig.run("claude"), Err("the file is locked"));
        assert!(lock.exists(), "the lock of another program stays");
        std::fs::remove_dir(&lock).unwrap();

        std::fs::set_permissions(rig.claude(), std::fs::Permissions::from_mode(0o400)).unwrap();
        assert_eq!(rig.run("claude"), Err("the file is read-only"));
        assert_eq!(std::fs::read_to_string(rig.claude()).unwrap(), "{}");
        assert!(!lock.exists());
    }

    #[test]
    fn a_link_stays_a_link() {
        let rig = Rig::new();
        let real = rig.home.join("work/real.json");
        std::fs::write(&real, "{}").unwrap();
        symlink(&real, rig.claude()).unwrap();
        assert_eq!(rig.run("claude"), Ok(true));
        assert!(rig.claude().symlink_metadata().unwrap().is_symlink());
        assert_eq!(rig.trusted(&real), true);
    }

    #[test]
    fn claude_uses_the_config_folder_of_the_worker_and_the_older_file_first() {
        let mut rig = Rig::new();
        let own = rig.home.join("own");
        std::fs::create_dir(&own).unwrap();
        std::fs::write(rig.claude(), "{}").unwrap();
        std::fs::write(own.join(".claude.json"), "{}").unwrap();
        rig.config = Some(own.clone());
        assert_eq!(rig.run("claude"), Ok(true));
        assert_eq!(rig.trusted(&own.join(".claude.json")), true);
        std::fs::write(own.join(".config.json"), "{}").unwrap();
        assert_eq!(rig.run("claude"), Ok(true));
        assert_eq!(rig.trusted(&own.join(".config.json")), true);
        assert_eq!(std::fs::read_to_string(rig.claude()).unwrap(), "{}");
        rig.config = Some("own".into());
        assert_eq!(rig.run("claude"), Err("the config folder is relative"));
    }

    #[test]
    fn only_the_real_folder_of_the_space_below_the_home_level_is_marked() {
        let rig = Rig::new();
        std::fs::write(rig.claude(), "{}").unwrap();
        std::fs::write(rig.agy(), "{}").unwrap();
        for program in ["claude", "agy"] {
            for wide in [Path::new("/"), rig.home.parent().unwrap(), &rig.home] {
                let refused = Err("the folder is or holds the home folder");
                assert_eq!(rig.run_in(program, wide), refused);
            }
        }
        for other in ["codex", "openclaude", "env", "bash", "npx"] {
            assert_eq!(rig.run(other), Ok(false));
        }
        let home = dirs::home_dir().unwrap();
        for wide in [Path::new("/"), &home] {
            assert!(asks_for_home("claude", wide) && asks_for_home("/opt/agy", wide));
            assert!(!asks_for_home("codex", wide));
        }
        assert!(!asks_for_home("claude", &rig.root));
        assert!(!asks_for_home("claude", &home.join("no such folder")));
        assert_eq!(std::fs::read_to_string(rig.claude()).unwrap(), "{}");
        assert_eq!(std::fs::read_to_string(rig.agy()).unwrap(), "{}");

        let link = rig.home.join("link");
        symlink(&rig.root, &link).unwrap();
        assert_eq!(rig.run_in("claude", &link), Ok(true));
        let projects = read(&rig.claude())["projects"].as_object().unwrap().clone();
        assert_eq!(
            projects.keys().collect::<Vec<_>>(),
            [rig.root.to_str().unwrap()]
        );
    }
}
