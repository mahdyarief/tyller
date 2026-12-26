//! The host's environment (Task 4.6).
//!
//! A host started from an AppImage or a bundle inherits `APPDIR`, `APPIMAGE`,
//! `LD_LIBRARY_PATH` and friends. Every shell the host ever spawns would
//! carry them, and after the launcher is gone those shells would break. So
//! the host is started with an allow-list:
//!
//! - kept: `HOME`, `USER`, `LOGNAME`, `PATH` (with bundle paths removed),
//!   `LANG`, `LC_*`, `XDG_*`, `SHELL`, `TERM`, `TZ`.
//! - everything else dropped, including `APPDIR`, `APPIMAGE`, `LD_*`,
//!   `GDK_*`, `GIO_*`, `GTK_*`, `QT_*`, `WEBKIT_*`, `PYTHON*`, `SNAP*` and
//!   every `TYLLER_*` the app sets for its own process.
//!
//! What a shell still needs on top of that arrives per terminal in
//! `PtySpec.env`, which the client sends and the host applies.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Variables kept by name.
const KEPT: &[&str] = &[
    "HOME", "USER", "LOGNAME", "PATH", "LANG", "SHELL", "TERM", "TZ",
];

/// Whether `key` survives the scrub.
pub fn kept(key: &str) -> bool {
    KEPT.contains(&key) || key.starts_with("LC_") || key.starts_with("XDG_")
}

/// The directories an AppImage or a bundle lives in, whose `PATH` entries
/// are removed.
pub fn bundle_roots(source: &[(OsString, OsString)]) -> Vec<OsString> {
    let mut roots = Vec::new();
    for (key, value) in source {
        match key.to_string_lossy().as_ref() {
            "APPDIR" => roots.push(value.clone()),
            "APPIMAGE" => {
                if let Some(parent) = Path::new(value).parent() {
                    roots.push(parent.as_os_str().to_os_string());
                }
            }
            _ => {}
        }
    }
    roots
}

/// `PATH` without the bundle's own directories: an AppImage's mount
/// (`/tmp/.mount_…`) and anything under `APPDIR`/`APPIMAGE`.
pub fn cleaned_path(path: &OsString, bundles: &[OsString]) -> OsString {
    let kept: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|entry| {
            let text = entry.to_string_lossy();
            !text.contains("/.mount_")
                && !bundles
                    .iter()
                    .any(|bundle| entry.starts_with(Path::new(bundle)))
        })
        .collect();
    std::env::join_paths(kept).unwrap_or_else(|_| path.clone())
}

/// The allow-listed environment, `PATH` cleaned.
pub fn scrub(source: &[(OsString, OsString)]) -> Vec<(OsString, OsString)> {
    let bundles = bundle_roots(source);
    source
        .iter()
        .filter_map(|(key, value)| {
            let name = key.to_string_lossy();
            if !kept(&name) {
                return None;
            }
            if name == "PATH" {
                return Some((key.clone(), cleaned_path(value, &bundles)));
            }
            Some((key.clone(), value.clone()))
        })
        .collect()
}

/// [`scrub`] of this process's environment, ready for a `Command`.
pub fn scrub_current() -> Vec<(OsString, OsString)> {
    let source: Vec<(OsString, OsString)> = std::env::vars_os().collect();
    scrub(&source)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(items: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        items
            .iter()
            .map(|(k, v)| (OsString::from(*k), OsString::from(*v)))
            .collect()
    }

    fn get<'a>(env: &'a [(OsString, OsString)], key: &str) -> Option<&'a str> {
        env.iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.to_str().unwrap())
    }

    #[test]
    fn the_launchers_variables_are_dropped_and_the_users_kept() {
        let source = pairs(&[
            ("HOME", "/home/ada"),
            ("USER", "dy"),
            ("LOGNAME", "dy"),
            ("PATH", "/usr/bin:/bin"),
            ("LANG", "en_US.UTF-8"),
            ("LC_ALL", "en_US.UTF-8"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("SHELL", "/bin/zsh"),
            ("TERM", "xterm-256color"),
            ("TZ", "Asia/Jakarta"),
            ("APPDIR", "/tmp/.mount_Tyller123"),
            ("APPIMAGE", "/home/ada/Tyller.AppImage"),
            ("LD_LIBRARY_PATH", "/tmp/.mount_Tyller123/usr/lib"),
            ("GDK_BACKEND", "wayland"),
            ("GIO_MODULE_DIR", "/tmp/.mount_Tyller123/usr/lib/gio"),
            ("GTK_THEME", "Adwaita:dark"),
            ("QT_QPA_PLATFORM", "xcb"),
            ("WEBKIT_DISABLE_COMPOSITING_MODE", "1"),
            ("PYTHONHOME", "/tmp/.mount_Tyller123/usr"),
            ("SNAP", "/snap/tyller"),
            ("TYLLER_CONTROL_ADDR", "127.0.0.1:1"),
        ]);
        let env = scrub(&source);
        assert_eq!(
            env.iter()
                .map(|(k, _)| k.to_str().unwrap())
                .collect::<Vec<_>>(),
            [
                "HOME",
                "USER",
                "LOGNAME",
                "PATH",
                "LANG",
                "LC_ALL",
                "XDG_RUNTIME_DIR",
                "SHELL",
                "TERM",
                "TZ"
            ]
        );
        assert_eq!(get(&env, "HOME"), Some("/home/ada"));
        assert_eq!(get(&env, "PATH"), Some("/usr/bin:/bin"));
    }

    #[cfg(unix)]
    #[test]
    fn the_bundles_paths_leave_path() {
        let source = pairs(&[
            ("APPDIR", "/tmp/.mount_Tyller123"),
            ("PATH", "/tmp/.mount_Tyller123/usr/bin:/tmp/.mount_Tyller123/bin:/usr/local/bin:/usr/bin:/bin"),
        ]);
        let env = scrub(&source);
        assert_eq!(get(&env, "PATH"), Some("/usr/local/bin:/usr/bin:/bin"));
    }

    #[cfg(unix)]
    #[test]
    fn an_appimages_own_directory_leaves_path_even_without_appdir() {
        let source = pairs(&[
            ("APPIMAGE", "/home/ada/Apps/Tyller.AppImage"),
            ("PATH", "/home/ada/Apps:/usr/bin:/bin"),
        ]);
        let env = scrub(&source);
        assert_eq!(get(&env, "PATH"), Some("/usr/bin:/bin"));
    }
}
