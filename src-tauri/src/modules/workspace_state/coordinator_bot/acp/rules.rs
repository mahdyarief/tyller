//! CommandCode has no field for developer instructions, unlike Codex. Its mods
//! can extend the system prompt, so the rules go there and not into the message.
use std::path::{Path, PathBuf};

const FOLDER: &str = "rules";

/// Returns the mod for `--mod`. The caller owns the private folder.
pub(super) fn write(dir: &Path, context: &str) -> Result<PathBuf, String> {
    let folder = dir.join(FOLDER);
    let module = folder.join("rules.mjs");
    std::fs::create_dir(&folder)
        .and_then(|()| std::fs::write(folder.join("rules.txt"), context))
        .and_then(|()| std::fs::write(&module, include_str!("rules.mjs")))
        .map_err(|_| "engine_unavailable")?;
    Ok(module)
}

/// Older versions ignore `--mod` in ACP. Then the rules must stay in the message.
/// Limited runs one verified version in a read-only mount, which cannot answer.
pub(super) fn loaded(dir: &Path, full: bool) -> bool {
    dir.join(FOLDER)
        .join(if full { "loaded" } else { "rules.mjs" })
        .is_file()
}
