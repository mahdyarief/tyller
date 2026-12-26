//! Finding files and text in a server's folder: the file finder's index,
//! grep and glob, through the real agent served in-process.

use tyller_workspace_core::env::WorkspaceEnv;

use super::testing::connected;
use crate::modules::fs::index::FileIndexState;
use crate::modules::fs::search::{run_search, SearchOptions};
use crate::modules::workspace::WorkspaceRegistry;

struct Remote {
    _dir: tempfile::TempDir,
    root: String,
    env: WorkspaceEnv,
    index: FileIndexState,
}

/// A repo with `src/lib.rs`, `src/app/main.rs`, a gitignored `build/`, and
/// `node_modules/` (pruned).
fn remote(name: &str) -> Remote {
    let env = WorkspaceEnv::Ssh {
        host: connected(name),
    };
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_string_lossy().replace('\\', "/");
    for sub in [
        "root/.git",
        "root/src/app",
        "root/build",
        "root/node_modules/pkg",
    ] {
        std::fs::create_dir_all(format!("{base}/{sub}")).unwrap();
    }
    std::fs::write(format!("{base}/root/.gitignore"), "build/\n").unwrap();
    std::fs::write(format!("{base}/root/src/lib.rs"), "pub fn needle() {}\n").unwrap();
    std::fs::write(
        format!("{base}/root/src/app/main.rs"),
        "fn main() { needle() }\n",
    )
    .unwrap();
    std::fs::write(format!("{base}/root/build/needle.rs"), "needle\n").unwrap();
    std::fs::write(
        format!("{base}/root/node_modules/pkg/needle.js"),
        "needle\n",
    )
    .unwrap();
    let root = WorkspaceRegistry::default()
        .authorize_in(&env, &format!("{base}/root"))
        .unwrap();
    Remote {
        _dir: dir,
        root,
        env,
        index: FileIndexState::default(),
    }
}

impl Remote {
    fn search_with(
        &self,
        query: &str,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<String>, String> {
        let options = SearchOptions {
            files_only: true,
            with_indices: false,
        };
        let result = run_search(
            &self.index,
            self.root.clone(),
            query.into(),
            None,
            Some(self.env.clone()),
            None,
            options,
            cancelled,
        )?;
        Ok(result.hits.into_iter().map(|hit| hit.path).collect())
    }
}

#[test]
fn a_cancelled_search_stops_and_a_missing_root_is_an_error() {
    let r = remote("search-cancel");
    assert!(r.search_with("main", &|| true).unwrap().is_empty());
    let missing = run_search(
        &r.index,
        format!("{}/nope", r.root),
        "main".into(),
        None,
        Some(r.env.clone()),
        None,
        SearchOptions {
            files_only: true,
            with_indices: false,
        },
        &|| false,
    );
    assert!(missing.is_err());
}

#[test]
fn remote_search_and_read_are_confined_to_the_authorized_folder() {
    use crate::modules::fs::confined::{read_file_in, run_glob, run_grep, run_read_dir};
    use crate::modules::fs::file::ReadResult;

    let env = WorkspaceEnv::Ssh {
        host: connected("search-ai"),
    };
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().to_string_lossy().replace('\\', "/");
    std::fs::create_dir_all(format!("{base}/root/src")).unwrap();
    for (name, text) in [
        ("src/lib.rs", "pub fn needle() {}\n"),
        ("server.key", "needle\n"),
        ("id_ed25519", "needle\n"),
        (".env", "NEEDLE=1\n"),
        ("notes.md", "a needle\n"),
    ] {
        std::fs::write(format!("{base}/root/{name}"), text).unwrap();
    }
    let registry = WorkspaceRegistry::default();
    let root = registry
        .authorize_in(&env, &format!("{base}/root"))
        .unwrap();

    let grep = run_grep(
        &registry,
        "needle".into(),
        root.clone(),
        None,
        Some(true),
        None,
        &env,
    )
    .unwrap();
    let mut rels: Vec<_> = grep.hits.iter().map(|hit| hit.rel.as_str()).collect();
    rels.sort();
    assert_eq!(rels, ["notes.md", "src/lib.rs"]);
    assert!(grep.hits.iter().all(|hit| hit.path.starts_with(&root)));

    let glob = run_glob(&registry, "**/*".into(), root.clone(), None, &env).unwrap();
    let mut rels: Vec<_> = glob.hits.iter().map(|hit| hit.rel.as_str()).collect();
    rels.sort();
    assert_eq!(rels, ["notes.md", "src/lib.rs"]);

    let mut names: Vec<_> = run_read_dir(&registry, &env, &root)
        .unwrap()
        .into_iter()
        .map(|entry| entry.name)
        .collect();
    names.sort();
    assert_eq!(names, ["notes.md", "src"]);

    let read = read_file_in(&registry, &env, &format!("{root}/src/lib.rs"), 1024).unwrap();
    assert!(matches!(read, ReadResult::Text { ref content, .. } if content.contains("needle")));
    let secret = read_file_in(&registry, &env, &format!("{root}/server.key"), 1024);
    assert_eq!(
        secret.err().as_deref(),
        Some("refused a file that may hold secrets")
    );
    // Outside the authorized folder.
    assert!(run_glob(&registry, "*".into(), base.clone(), None, &env).is_err());
}
