//! Compares paths as the tabs hold them.

use tyller_workspace_core::env::WorkspaceEnv;

pub(super) fn drive_path(path: &str) -> Option<(u8, &str)> {
    let [drive, b':', b'/' | b'\\', ..] = path.as_bytes() else {
        return None;
    };
    drive
        .is_ascii_alphabetic()
        .then_some((drive.to_ascii_uppercase(), &path[3..]))
}

pub(super) fn normalize_path(path: &str) -> std::borrow::Cow<'_, str> {
    // Windows paths can arrive with either separator. In a POSIX absolute
    // path a backslash belongs to the filename.
    if (path.starts_with('/') && !path.starts_with("//")) || !path.contains('\\') {
        path.into()
    } else {
        path.replace('\\', "/").into()
    }
}

pub(super) fn suffix_under<'a>(path: &'a str, root: &str, env: &WorkspaceEnv) -> Option<&'a str> {
    let (path, root) = match (env, drive_path(path), drive_path(root)) {
        (WorkspaceEnv::Local, Some((a, path)), Some((b, root))) if a == b => (path, root),
        _ => (path, root),
    };
    path.strip_prefix(root)
        .filter(|suffix| suffix.is_empty() || suffix.starts_with('/'))
}

pub(super) fn is_markdown(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        ["md", "markdown", "mdx"]
            .iter()
            .any(|kind| extension.eq_ignore_ascii_case(kind))
    })
}
