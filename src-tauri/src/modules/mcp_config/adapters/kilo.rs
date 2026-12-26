use super::*;

pub(super) fn file(root: &Path) -> &'static str {
    for path in [".kilo/kilo.json", "kilo.jsonc", ".kilo/kilo.jsonc"] {
        if exists(root, path) {
            return path;
        }
    }
    "kilo.json"
}

pub(super) fn normalize(entry: &mut Fields) -> Result<(), String> {
    opencode::normalize(entry)
}

pub(super) fn encode(entry: &mut Fields) -> Result<(), String> {
    opencode::encode(entry)
}
