//! Relative upload paths, validated segment by segment.
//!
//! The browser names each uploaded file and folder with a `/`-separated
//! relative path; nothing in it may reach outside the upload's staging folder
//! or the destination the user chose. Every segment is checked here, once, and
//! the path is later rebuilt from the checked segments only.

use std::path::{Path, PathBuf};

/// Splits `path` into its segments after checking every one of them.
///
/// Rejected: an empty path, an absolute path, `\`, NUL, empty segments
/// (`a//b`), `.` and `..`, and segments over 255 bytes. With
/// `windows_rules`, the names Windows cannot store (`CON`, `NUL`, `COM1`…),
/// trailing dots and trailing spaces are rejected too.
pub fn checked_relative(path: &str, windows_rules: bool) -> Result<Vec<String>, String> {
    if path.is_empty() {
        return Err("empty upload path".into());
    }
    if path.contains('\0') {
        return Err("upload path contains NUL".into());
    }
    if path.contains('\\') {
        return Err("upload path uses a backslash".into());
    }
    if path.starts_with('/') {
        return Err("upload path is absolute".into());
    }
    let mut segments = Vec::new();
    for segment in path.split('/') {
        if segment.is_empty() {
            return Err("upload path has an empty segment".into());
        }
        if segment == "." || segment == ".." {
            return Err("upload path has a relative segment".into());
        }
        if segment.len() > 255 {
            return Err("upload path segment is too long".into());
        }
        if windows_rules && !windows_segment_ok(segment) {
            return Err(format!(
                "upload path segment is not a Windows name: {segment}"
            ));
        }
        segments.push(segment.to_string());
    }
    Ok(segments)
}

/// Joins checked segments under a root. The caller may only pass segments
/// from [`checked_relative`], so the result always stays under `root`.
pub fn staging_join(root: &Path, segments: &[String]) -> PathBuf {
    let mut joined = root.to_path_buf();
    for segment in segments {
        joined.push(segment);
    }
    debug_assert!(joined.starts_with(root), "staging path escaped its root");
    joined
}

fn windows_segment_ok(segment: &str) -> bool {
    if segment.ends_with('.') || segment.ends_with(' ') {
        return false;
    }
    let stem = segment.split('.').next().unwrap_or(segment);
    let upper = stem.to_ascii_uppercase();
    !matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(path: &str) -> Vec<String> {
        checked_relative(path, true).unwrap_or_else(|e| panic!("{path} should pass: {e}"))
    }

    fn bad(path: &str) {
        assert!(
            checked_relative(path, true).is_err(),
            "{path:?} should fail"
        );
        assert!(
            checked_relative(path, false).is_err(),
            "{path:?} should fail"
        );
    }

    #[test]
    fn a_nested_file_name_splits_into_its_segments() {
        assert_eq!(ok("a/b/c.txt"), vec!["a", "b", "c.txt"]);
        assert_eq!(ok("file.txt"), vec!["file.txt"]);
        assert_eq!(ok(".env"), vec![".env"]);
        assert_eq!(ok("Laporan Q3 — final.pdf"), vec!["Laporan Q3 — final.pdf"]);
    }

    #[test]
    fn traversal_absolute_and_malformed_paths_are_refused() {
        bad("");
        bad("../x");
        bad("a/../../x");
        bad("/etc/passwd");
        bad("a//b");
        bad("a/./b");
        bad("a/");
        bad("a\\b");
        bad("C:\\x");
        bad("a\0b");
        bad(&format!("{}/x", "a".repeat(256)));
        // Exactly 255 bytes is still a name the file systems accept.
        assert!(checked_relative(&format!("{}/x", "a".repeat(255)), true).is_ok());
    }

    #[test]
    fn windows_reserved_names_trailing_dots_and_spaces_are_refused_there_only() {
        for path in [
            "CON.txt", "com1", "NUL", "LPT9.log", "name.", "name ", "a/CON",
        ] {
            assert!(
                checked_relative(path, true).is_err(),
                "{path:?} should fail with Windows rules"
            );
        }
        // On Unix the same names are ordinary files.
        assert!(checked_relative("CON.txt", false).is_ok());
        assert!(checked_relative("com1", false).is_ok());
        assert!(checked_relative("name.", false).is_ok());
        assert!(checked_relative("name ", false).is_ok());
        // Case does not matter for a reserved name, but an unrelated one is fine.
        assert!(checked_relative("console.txt", true).is_ok());
        assert!(checked_relative("com10", true).is_ok());
    }

    #[test]
    fn a_checked_path_joined_under_a_root_stays_under_it() {
        let root = tempfile::tempdir().unwrap();
        let segments = ok("a/b/c.txt");
        let joined = staging_join(root.path(), &segments);
        assert!(joined.starts_with(root.path()));
        assert!(joined.ends_with("c.txt"));
    }
}
