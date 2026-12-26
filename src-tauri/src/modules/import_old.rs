//! A person who had Terax keeps their data: the first start under the new
//! identifier copies the old folders. The old ones are never changed.

use std::path::{Path, PathBuf};
use std::{fs, io};

const PRODUCT: &str = "io.github.mahdyarief.tyller";
/// Tried in this order, after the folder `TYLLER_IMPORT_FROM` names.
const OLD: [&str; 2] = ["app.crynta.terax.dy.solid2", "app.crynta.terax"];

/// Runs before anything opens the data folder. A failure only means a start
/// without the old data; the next start tries again.
pub fn at_start(identifier: &str) {
    let named = std::env::var_os("TYLLER_IMPORT_FROM").map(PathBuf::from);
    let mut bases: Vec<PathBuf> = Vec::new();
    // Data first: the named folder stands for it. Config and local data follow
    // where the system keeps them apart.
    for base in [dirs::data_dir(), dirs::config_dir(), dirs::data_local_dir()]
        .into_iter()
        .flatten()
    {
        if !bases.contains(&base) {
            bases.push(base);
        }
    }
    // A lab or test identifier never takes a person's data by itself.
    let product = identifier == PRODUCT;
    let mut jobs: Vec<(PathBuf, Vec<PathBuf>, &[&str])> = Vec::new();
    for (index, base) in bases.iter().enumerate() {
        let mut from: Vec<PathBuf> = named.iter().filter(|_| index == 0).cloned().collect();
        from.extend(OLD.iter().filter(|_| product).map(|name| base.join(name)));
        jobs.push((base.join(identifier), from, &[]));
    }
    // The task records beside the worktrees. The worktrees stay where git knows them.
    if let Some(home) = dirs::home_dir().filter(|_| product) {
        jobs.push((
            home.join(".tyller"),
            vec![home.join(".terax")],
            &["worktrees"],
        ));
    }
    for (new, from, skip) in jobs {
        match import(&new, &from, skip) {
            Ok(Some(old)) => eprintln!("tyller: copied {} into {}", old.display(), new.display()),
            Ok(None) => {}
            Err(error) => eprintln!("tyller: old data for {} not copied: {error}", new.display()),
        }
    }
}

/// Copies the first folder of `from` that exists to `new`, only when `new`
/// does not exist yet. Returns the folder it copied from.
fn import(new: &Path, from: &[PathBuf], skip: &[&str]) -> io::Result<Option<PathBuf>> {
    if new.symlink_metadata().is_ok() {
        return Ok(None);
    }
    let Some(old) = from.iter().find(|dir| dir.is_dir()) else {
        return Ok(None);
    };
    // Filled beside the target and renamed last, so the new folder is whole or absent.
    let mut staging = new.as_os_str().to_owned();
    staging.push(format!(".importing-{}", std::process::id()));
    let staging = PathBuf::from(staging);
    let _ = fs::remove_dir_all(&staging);
    let done = copy_dir(old, &staging, skip).and_then(|()| fs::rename(&staging, new));
    if done.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    done.map(|()| Some(old.clone()))
}

fn copy_dir(from: &Path, to: &Path, skip: &[&str]) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // The program looks for its files under the new name; their contents stay as they are.
        let (source, target) = (entry.path(), to.join(name.replace("terax", "tyller")));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            // Caches are rebuilt; they are the largest and least stable part.
            if !name.to_lowercase().contains("cache") && !skip.contains(&name.as_str()) {
                copy_dir(&source, &target, &[])?;
            }
        } else if kind.is_file() {
            fs::copy(&source, &target)?;
        } else if kind.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(fs::read_link(&source)?, &target)?;
        }
        // Sockets and pipes belong to a running program, not to the data.
    }
    fs::set_permissions(to, fs::metadata(from)?.permissions())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// Every file under `dir` with its bytes, and every folder.
    fn snapshot(dir: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
        let mut all = BTreeMap::new();
        let mut left = vec![dir.to_path_buf()];
        while let Some(next) = left.pop() {
            for entry in fs::read_dir(&next).unwrap() {
                let path = entry.unwrap().path();
                let name = path.strip_prefix(dir).unwrap().to_path_buf();
                if path.is_dir() {
                    all.insert(name, None);
                    left.push(path);
                } else {
                    all.insert(name, Some(fs::read(&path).unwrap()));
                }
            }
        }
        all
    }

    fn old_profile(dir: &Path) {
        write(
            &dir.join("terax-settings.json"),
            r#"{"themeId":"terax-default"}"#,
        );
        write(
            &dir.join("terax-spaces.json"),
            r#"{"spaces":[{"name":"Work"}]}"#,
        );
        write(
            &dir.join("remote-devices.json"),
            r#"{"devices":[{"id":"phone"}]}"#,
        );
        write(
            &dir.join("tasks/space-1.json"),
            r#"{"tasks":[{"id":1,"setBy":"terax"}]}"#,
        );
        write(&dir.join("WebKitCache/blob"), "rebuilt anyway");
    }

    #[test]
    fn the_first_start_copies_the_old_folder_and_the_second_copies_nothing() {
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("app.crynta.terax");
        old_profile(&old);
        let before = snapshot(&old);

        let new = base.path().join(PRODUCT);
        let from = [base.path().join(OLD[0]), old.clone()];
        assert_eq!(import(&new, &from, &[]).unwrap(), Some(old.clone()));

        // The same bytes, under the names the program now looks for.
        let expected: BTreeMap<_, _> = before
            .iter()
            .filter(|(name, _)| !name.starts_with("WebKitCache"))
            .map(|(name, bytes)| {
                (
                    PathBuf::from(name.to_string_lossy().replace("terax", "tyller")),
                    bytes.clone(),
                )
            })
            .collect();
        assert!(expected.contains_key(Path::new("tyller-spaces.json")));
        assert_eq!(
            snapshot(&new),
            expected,
            "pairing, Spaces, settings and task lists, no cache"
        );
        assert_eq!(snapshot(&old), before, "the old folder is unchanged");

        // What the new program writes afterwards is never overwritten by a later start.
        write(&new.join("tyller-settings.json"), "changed since");
        write(
            &old.join("late.json"),
            "written by the old program afterwards",
        );
        assert_eq!(import(&new, &from, &[]).unwrap(), None);
        assert_eq!(
            fs::read_to_string(new.join("tyller-settings.json")).unwrap(),
            "changed since"
        );
        assert!(!new.join("late.json").exists());
        let left: Vec<_> = fs::read_dir(base.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 2, "no staging folder stays: {left:?}");
    }

    #[test]
    fn the_first_folder_that_exists_is_taken_and_worktrees_stay() {
        let base = tempfile::tempdir().unwrap();
        let named = base.path().join("named");
        let solid = base.path().join(OLD[0]);
        write(&solid.join("who"), "solid");
        write(&solid.join("worktrees/task/file"), "git knows this place");
        write(&base.path().join(OLD[1]).join("who"), "first");
        let new = base.path().join(PRODUCT);

        // A named folder that does not exist is passed over.
        let from = [named, solid.clone(), base.path().join(OLD[1])];
        assert_eq!(import(&new, &from, &["worktrees"]).unwrap(), Some(solid));
        assert_eq!(fs::read_to_string(new.join("who")).unwrap(), "solid");
        assert!(!new.join("worktrees").exists());
        // Nothing to copy from is not an error, and makes no folder.
        let other = base.path().join("other");
        assert_eq!(
            import(&other, &[base.path().join("missing")], &[]).unwrap(),
            None
        );
        assert!(!other.exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_that_fails_half_way_leaves_no_new_folder() {
        use std::os::unix::fs::PermissionsExt;
        let base = tempfile::tempdir().unwrap();
        let old = base.path().join("app.crynta.terax");
        old_profile(&old);
        let locked = old.join("zz-locked");
        write(&locked.join("inside"), "x");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = fs::read_dir(&locked).is_err();

        let result = import(&base.path().join(PRODUCT), std::slice::from_ref(&old), &[]);

        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        if !unreadable {
            return; // root reads everything; nothing fails to copy
        }
        assert!(result.is_err());
        let left: Vec<_> = fs::read_dir(base.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            left,
            [std::ffi::OsString::from("app.crynta.terax")],
            "neither the new folder nor a half one"
        );
    }
}
