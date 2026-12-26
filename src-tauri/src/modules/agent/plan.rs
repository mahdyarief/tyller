use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::hooks::{companion, find, json_after, owned_after, pi_after, retire_old, Action};
use super::{
    HooksPlan, KILO_FAMILY, KILO_PLUGIN_DIR, KILO_TUI, OPENCODE_FAMILY, OPENCODE_PLUGIN_DIR,
    OPENCODE_TUI, OPENCODE_TUI_FILE, PI_EXTENSION_DIR, PI_EXTENSION_FILE,
};

pub(super) fn home() -> Result<PathBuf, String> {
    dirs::home_dir().ok_or_else(|| "could not resolve home dir".to_string())
}

pub(super) fn config_path(home: &Path, agent: &str) -> Result<PathBuf, String> {
    let (dir, file) = match agent {
        "pi" => (PI_EXTENSION_DIR, PI_EXTENSION_FILE),
        "opencode" => (OPENCODE_PLUGIN_DIR, OPENCODE_TUI_FILE),
        "kilo" => (KILO_PLUGIN_DIR, OPENCODE_TUI_FILE),
        _ => {
            let spec = find(agent)?;
            (spec.dir, spec.file)
        }
    };
    Ok(home.join(dir).join(file))
}

/// The home folder a config path of `agent` lies in, for the files beside it.
fn home_of(path: &Path, agent: &str) -> PathBuf {
    let depth = match agent {
        "pi" | "kilo" => 4,
        "opencode" => 5,
        _ => return PathBuf::new(),
    };
    path.ancestors()
        .nth(depth)
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

pub(super) fn read_existing(path: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

pub(super) fn plan_at(
    agent: &str,
    action: Action,
    path: &Path,
    existing: Option<String>,
    windows: bool,
) -> Result<HooksPlan, String> {
    let after = if agent == "pi" {
        pi_after(existing.as_deref(), action, path)?
    } else if agent == "opencode" {
        owned_after(
            existing.as_deref(),
            action,
            path,
            OPENCODE_FAMILY,
            OPENCODE_TUI.to_string(),
        )?
    } else if agent == "kilo" {
        owned_after(
            existing.as_deref(),
            action,
            path,
            KILO_FAMILY,
            KILO_TUI.to_string(),
        )?
    } else {
        json_after(find(agent)?, existing.as_deref(), action, windows, path)?
    };
    // Asked first: a second file Tyller may not edit refuses the plan before any write.
    let changed = companion(agent, path, action, false)?
        || retire_old(&home_of(path, agent), agent, false)?
        || after != existing;
    Ok(HooksPlan {
        agent: agent.to_string(),
        action: action.as_str().to_string(),
        path: path.display().to_string(),
        before: existing,
        after,
        changed,
    })
}

pub(super) fn plan(agent: &str, action: Action) -> Result<HooksPlan, String> {
    plan_in(&home()?, agent, action)
}

pub(super) fn plan_in(home: &Path, agent: &str, action: Action) -> Result<HooksPlan, String> {
    let path = config_path(home, agent)?;
    let existing = read_existing(&path)?;
    plan_at(agent, action, &path, existing, cfg!(windows))
}

/// Writes through a symlink instead of replacing it (dotfile managers link
/// these files), and keeps the permissions the user chose.
fn write_target(path: &Path) -> Result<PathBuf, String> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            std::fs::canonicalize(path).map_err(|e| format!("resolve {}: {e}", path.display()))
        }
        Ok(_) => Ok(path.to_path_buf()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(e) => Err(format!("inspect {}: {e}", path.display())),
    }
}

pub(super) fn write_atomic(path: &Path, contents: &str) -> Result<(), String> {
    let target = write_target(path)?;
    let dir = target
        .parent()
        .ok_or_else(|| format!("{} has no parent directory", target.display()))?;
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (mut file, tmp) = create_temp(dir, &name)?;
    let written = file
        .write_all(contents.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("write {}: {e}", tmp.display()));
    }
    // Widening to the target's mode is safe: the contents were private until now.
    if let Ok(metadata) = std::fs::metadata(&target) {
        let _ = std::fs::set_permissions(&tmp, metadata.permissions());
    }
    std::fs::rename(&tmp, &target).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("rename into {}: {e}", target.display())
    })
}

/// A fresh, private (0600 on Unix) sibling of the target, never shared with a
/// concurrent write.
pub(super) fn create_temp(dir: &Path, name: &str) -> Result<(std::fs::File, PathBuf), String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".{name}.tyller-tmp-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let file = options
        .open(&tmp)
        .map_err(|e| format!("create {}: {e}", tmp.display()))?;
    Ok((file, tmp))
}

pub(super) fn apply_plan(plan: &HooksPlan) -> Result<(), String> {
    let path = PathBuf::from(&plan.path);
    if read_existing(&path)? != plan.before {
        return Err(format!(
            "{} changed since the preview; review the new diff first",
            path.display()
        ));
    }
    if !plan.changed {
        return Ok(());
    }
    companion(&plan.agent, &path, Action::parse(&plan.action)?, true)?;
    retire_old(&home_of(&path, &plan.agent), &plan.agent, true)?;
    if plan.after == plan.before {
        return Ok(());
    }
    write_or_remove(&path, plan.after.as_deref())
}

pub(super) fn write_or_remove(path: &Path, contents: Option<&str>) -> Result<(), String> {
    match contents {
        Some(contents) => write_atomic(path, contents),
        None => {
            let target = write_target(path)?;
            std::fs::remove_file(&target).map_err(|e| format!("remove {}: {e}", target.display()))
        }
    }
}

pub(super) fn run_action(agent: &str, action: Action) -> Result<(), String> {
    apply_plan(&plan(agent, action)?)
}

/// Agents whose hooks Tyller turns on itself when it starts them as a worker or
/// coordinator; the others wait for a person to enable them.
const TURNED_ON_AT_START: [&str; 4] = ["opencode", "openclaude", "commandcode", "kilo"];

/// Does what the Enable button does, before Tyller starts `program`. A failure
/// never stops the start: the next task then begins a new conversation.
pub(crate) fn turn_on_hooks(program: &str) {
    if let Err(error) = home().and_then(|home| turn_on_hooks_in(&home, program)) {
        log::warn!("agent hooks not turned on: {error}");
    }
}

pub(crate) fn turn_on_hooks_in(home: &Path, program: &str) -> Result<(), String> {
    let stem = Path::new(program)
        .file_stem()
        .and_then(|stem| stem.to_str());
    match TURNED_ON_AT_START
        .into_iter()
        .find(|agent| Some(*agent) == stem)
    {
        Some(agent) => apply_plan(&plan_in(home, agent, Action::Install)?),
        None => Ok(()),
    }
}
