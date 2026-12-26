//! Package stores are already shared by their native tools. Never copy an
//! install or join two mutable output directories to save space.
use super::*;

const LOW_SPACE: u64 = 1 << 30;

fn low_space(bytes: u64) -> bool {
    bytes < LOW_SPACE
}

pub(super) fn low_disk(home: &Path) -> bool {
    let target = home.join(".tyller/worktrees");
    let Ok(disks) = sysinfo::Disks::new_with_refreshed_list() else {
        return false;
    };
    disks
        .iter()
        .filter(|d| target.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().components().count())
        .is_some_and(|d| low_space(d.available_space()))
}

pub(super) fn cache_stores(root: &Path) -> Vec<String> {
    [
        ("Cargo.toml", "Cargo registry"),
        ("pnpm-lock.yaml", "pnpm store"),
        ("package-lock.json", "npm cache"),
        ("yarn.lock", "Yarn cache"),
    ]
    .into_iter()
    .filter(|(name, _)| {
        root.join(name)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
    })
    .map(|(_, name)| name.to_owned())
    .collect()
}

pub(crate) fn managed(root: &Path) -> bool {
    root.parent()
        .and_then(Path::parent)
        .is_some_and(|dir| dir.ends_with(".tyller/worktrees"))
        && root.join(".git").is_file()
}

// Only reuse existing, explicitly configured absolute cache locations.
// Unset values retain the tool's own platform defaults.
pub(crate) fn worker_cache_env(root: &Path) -> Vec<(&'static str, PathBuf)> {
    [
        ("Cargo.toml", "CARGO_HOME"),
        ("package-lock.json", "npm_config_cache"),
        ("yarn.lock", "YARN_CACHE_FOLDER"),
    ]
    .into_iter()
    .filter_map(|(file, key)| {
        if !root
            .join(file)
            .symlink_metadata()
            .is_ok_and(|m| m.is_file())
        {
            return None;
        }
        let dir = PathBuf::from(std::env::var_os(key)?);
        (dir.is_absolute() && dir.is_dir() && !dir.starts_with(root)).then_some((key, dir))
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::git::testutil::scratch;
    #[test]
    fn one_gib_is_the_warning_boundary() {
        assert!(!low_space(1 << 30));
        assert!(low_space((1 << 30) - 1));
    }
    #[test]
    fn partial_measurement_and_different_locks_never_create_install_links() {
        let (_a, a) = scratch();
        let (_b, b) = scratch();
        for (dir, version) in [(&a, "1"), (&b, "2")] {
            std::fs::write(dir.join("pnpm-lock.yaml"), version).unwrap();
            std::fs::write(dir.join("Cargo.toml"), "").unwrap();
            assert_eq!(cache_stores(dir), ["Cargo registry", "pnpm store"]);
            assert!(!dir.join("node_modules").exists());
            assert!(!dir.join("target").exists());
            assert!(measure(dir, 1, Duration::from_secs(1)).truncated);
        }
    }
    #[cfg(unix)]
    #[test]
    fn replaced_cache_link_is_never_counted_as_local_data() {
        let (_a, a) = scratch();
        let (_b, b) = scratch();
        std::fs::write(b.join("data"), [1u8; 1024]).unwrap();
        std::os::unix::fs::symlink(&b, a.join("cache")).unwrap();
        assert_eq!(measure(&a, 100, Duration::from_secs(1)).bytes, 0);
        assert!(b.join("data").is_file());
    }
}
