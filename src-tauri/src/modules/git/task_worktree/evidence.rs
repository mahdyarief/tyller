//! Read-only evidence from a local Space and its authorized worktrees.
//! A failed or incomplete observation cannot certify a checkout.
// Only Unix serves the Coordinator's tools.
#![cfg_attr(not(unix), allow(dead_code))]

use super::{
    cleanup, inventory, open, placement, to_canon, ResolvedGitDirectory, WorkspaceEnv,
    WorkspaceRegistry,
};
use crate::modules::git::plumbing::common_dir;
use crate::modules::git::process::{run_git_with, RunOptions};
use crate::modules::git::watch::{stamp_of, Stamp};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Checkout {
    common: String,
    path: String,
    registration: Option<String>,
    branch: String,
    commit: String,
    tree: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) struct Source {
    base: String,
    checkout: Checkout,
}
impl Source {
    pub(crate) fn commit(&self) -> &str {
        &self.checkout.commit
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Problem {
    NotGit,
    Unavailable,
    WrongCheckout,
    Dirty,
    HiddenChanges,
    NoChanges,
    WrongBase,
    MissingCommit,
    DifferentContent,
    Changed,
}

type Result<T> = std::result::Result<T, Problem>;

struct Probe {
    repo: ResolvedGitDirectory,
    common: String,
    registration: Option<String>,
    deadline: Instant,
}

fn oid(value: &str) -> Result<&str> {
    if !matches!(value.len(), 40 | 64) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Problem::Unavailable);
    }
    Ok(value)
}

impl Probe {
    fn new(registry: &WorkspaceRegistry, root: &str, path: &str) -> Result<Self> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let authorized = |dir: &str| {
            let path = Path::new(dir);
            registry.is_authorized(path) && path.canonicalize().is_ok_and(|p| to_canon(p) == dir)
        };
        if !authorized(root) || !authorized(path) {
            return Err(Problem::WrongCheckout);
        }
        if placement::outside_git(Path::new(root)) {
            return Err(Problem::NotGit);
        }
        let worktree = |dir: &str| {
            let repo =
                open(registry, dir, &WorkspaceEnv::Local).map_err(|_| Problem::Unavailable)?;
            if to_canon(&repo.local_path) != dir {
                return Err(Problem::WrongCheckout);
            }
            Ok(repo)
        };
        let space = worktree(root)?;
        let common = common_dir(&space).map_err(|_| Problem::Unavailable)?;
        let (repo, registration) = if root == path {
            (space, None)
        } else {
            let dir = Path::new(path);
            if !inventory::backlink(dir, &common).unwrap_or(false) {
                return Err(Problem::WrongCheckout);
            }
            let registration = cleanup::registration(dir).map_err(|_| Problem::WrongCheckout)?;
            (worktree(path)?, Some(registration))
        };
        Ok(Self {
            repo,
            common: to_canon(common),
            registration,
            deadline,
        })
    }

    fn read(&self, args: &[&str], absent: Problem) -> Result<Vec<u8>> {
        let left = self
            .deadline
            .checked_duration_since(Instant::now())
            .ok_or(Problem::Unavailable)?;
        let options = RunOptions {
            env: vec![
                ("GIT_NO_LAZY_FETCH".into(), "1".into()),
                ("GIT_ALLOW_PROTOCOL".into(), "".into()),
            ],
            ..Default::default()
        };
        let flags = [
            "--no-replace-objects",
            "--no-optional-locks",
            "-c",
            "core.untrackedCache=false",
        ];
        let out = run_git_with(
            &self.repo.workspace,
            Some(&self.repo.git_path),
            flags.iter().chain(args),
            left.as_secs().clamp(1, 3),
            options,
        )
        .map_err(|_| Problem::Unavailable)?;
        if out.timed_out || out.truncated || !out.stderr.is_empty() {
            return Err(Problem::Unavailable);
        }
        match out.exit_code {
            Some(0) => Ok(out.stdout),
            Some(1) => Err(absent),
            _ => Err(Problem::Unavailable),
        }
    }

    fn clean(&self, branch: Option<&str>) -> Result<Checkout> {
        // Git status alone hides assume-unchanged and skip-worktree entries.
        let files = self.read(&["ls-files", "-v", "--stage", "-z"], Problem::Unavailable)?;
        if files.split(|b| *b == 0).any(|line| {
            !line.is_empty() && (!line.starts_with(b"H ") || line.starts_with(b"H 160000 "))
        }) {
            return Err(Problem::HiddenChanges);
        }
        let status = self.read(
            &[
                "status",
                "--porcelain=v2",
                "--branch",
                "--no-ahead-behind",
                "--no-renames",
                "--ignore-submodules=none",
                "--untracked-files=normal",
                "-z",
            ],
            Problem::Unavailable,
        )?;
        let mut headers = status.split(|b| *b == 0).filter(|s| !s.is_empty());
        let header = |line: &[u8], prefix: &str| {
            std::str::from_utf8(line)
                .ok()
                .and_then(|s| s.strip_prefix(prefix))
                .map(str::to_owned)
                .ok_or(Problem::Unavailable)
        };
        let commit = header(headers.next().unwrap_or_default(), "# branch.oid ")?;
        let name = header(headers.next().unwrap_or_default(), "# branch.head ")?;
        if headers.any(|line| !line.starts_with(b"# ")) {
            return Err(Problem::Dirty);
        }
        if branch.is_some_and(|expected| expected != name) {
            return Err(Problem::WrongCheckout);
        }
        let tree = self.tree(&commit)?;
        Ok(Checkout {
            common: self.common.clone(),
            path: to_canon(&self.repo.local_path),
            registration: self.registration.clone(),
            branch: name,
            commit,
            tree,
        })
    }

    fn tree(&self, commit: &str) -> Result<String> {
        let raw = self.read(
            &[
                "rev-parse",
                "--verify",
                &format!("{}^{{tree}}", oid(commit)?),
            ],
            Problem::Unavailable,
        )?;
        let text = std::str::from_utf8(&raw).map_err(|_| Problem::Unavailable)?;
        Ok(oid(text.trim_end())?.to_owned())
    }

    fn ancestor(&self, from: &str, to: &str, missing: Problem) -> Result<()> {
        self.read(
            &["merge-base", "--is-ancestor", oid(from)?, oid(to)?],
            missing,
        )?;
        Ok(())
    }

    // For the same base, equal raw records mean equal modes and object IDs,
    // including deletions. Keep paths as bytes, even for non-UTF8 filenames.
    fn changes(&self, base: &str, tip: &str) -> Result<HashMap<Vec<u8>, Vec<u8>>> {
        let raw = self.read(
            &[
                "diff-tree",
                "--raw",
                "-r",
                "--no-commit-id",
                "--no-abbrev",
                "--no-renames",
                "--ignore-submodules=none",
                "-z",
                oid(base)?,
                oid(tip)?,
                "--",
            ],
            Problem::Unavailable,
        )?;
        let mut changes = HashMap::new();
        let mut fields = raw.split(|b| *b == 0);
        while let Some(header) = fields.next().filter(|s| !s.is_empty()) {
            let name = fields
                .next()
                .filter(|s| !s.is_empty())
                .ok_or(Problem::Unavailable)?;
            if !header.starts_with(b":") || changes.insert(name.to_vec(), header.to_vec()).is_some()
            {
                return Err(Problem::Unavailable);
            }
        }
        Ok(changes)
    }
}

pub(crate) fn source(
    registry: &WorkspaceRegistry,
    root: &str,
    path: &str,
    branch: &str,
    base: &str,
) -> Result<Source> {
    let probe = Probe::new(registry, root, path)?;
    let checkout = probe.clean(Some(branch))?;
    probe.ancestor(base, &checkout.commit, Problem::WrongBase)?;
    if checkout.tree == probe.tree(base)? {
        return Err(Problem::NoChanges);
    }
    Ok(Source {
        base: base.into(),
        checkout,
    })
}

pub(crate) fn checkout(
    registry: &WorkspaceRegistry,
    root: &str,
    path: &str,
    branch: Option<&str>,
) -> Result<Checkout> {
    Probe::new(registry, root, path)?.clean(branch)
}

pub(crate) fn candidate<'a>(
    registry: &WorkspaceRegistry,
    root: &str,
    path: &str,
    branch: Option<&str>,
    base: Option<&str>,
    sources: impl Iterator<Item = &'a Source>,
) -> Result<Checkout> {
    let probe = Probe::new(registry, root, path)?;
    let current = probe.clean(branch)?;
    if let Some(base) = base {
        probe.ancestor(base, &current.commit, Problem::WrongBase)?;
    }
    let mut changes = None;
    for source in sources {
        let part = &source.checkout;
        if part.common != current.common || probe.tree(&part.commit)? != part.tree {
            return Err(Problem::WrongCheckout);
        }
        probe.ancestor(&source.base, &part.commit, Problem::WrongBase)?;
        probe.ancestor(&part.commit, &current.commit, Problem::MissingCommit)?;
        let required = probe.changes(&source.base, &part.commit)?;
        if required.is_empty() {
            return Err(Problem::NoChanges);
        }
        if !matches!(&changes, Some((base, _)) if *base == &source.base) {
            changes = Some((&source.base, probe.changes(&source.base, &current.commit)?));
        }
        let (_, actual) = changes.as_ref().ok_or(Problem::Unavailable)?;
        if required
            .iter()
            .any(|(name, change)| actual.get(name) != Some(change))
        {
            return Err(Problem::DifferentContent);
        }
    }
    if changes.is_none() {
        return Err(Problem::NoChanges);
    }
    if probe.clean(branch)? != current {
        return Err(Problem::Changed);
    }
    Ok(current)
}

/// Capture before the final Git proof. Admission checks only local metadata
/// and current grants, never starts a Git process while holding host locks.
pub(crate) struct Version {
    root: String,
    path: String,
    files: Vec<(PathBuf, Stamp)>,
}

impl Checkout {
    pub(crate) fn version(&self, registry: &WorkspaceRegistry, root: &str) -> Result<Version> {
        let probe = Probe::new(registry, root, &self.path)?;
        if probe.common != self.common
            || probe.registration != self.registration
            || !crate::modules::git::refs::is_plausible_ref_name(&self.branch)
        {
            return Err(Problem::WrongCheckout);
        }
        let dir = crate::modules::git::plumbing::git_dir(&probe.repo)
            .map_err(|_| Problem::Unavailable)?;
        let common = Path::new(&probe.common);
        let files = [
            dir.join("HEAD"),
            dir.join("index"),
            common.join("refs/heads").join(&self.branch),
            common.join("packed-refs"),
            Path::new(&self.path).join(".git"),
        ]
        .map(|path| {
            let stamp = stamp_of(&path);
            (path, stamp)
        });
        if files[0].1.is_none()
            || files[4].1.is_none()
            || (files[2].1.is_none() && files[3].1.is_none() && self.branch != "(detached)")
        {
            return Err(Problem::Unavailable);
        }
        Ok(Version {
            root: root.into(),
            path: self.path.clone(),
            files: files.into(),
        })
    }
}

impl Version {
    pub(crate) fn confirm(&self, registry: &WorkspaceRegistry) -> Result<()> {
        for path in [&self.root, &self.path] {
            let dir = Path::new(path);
            if !registry.is_authorized(dir)
                || !dir.canonicalize().is_ok_and(|p| to_canon(p) == *path)
            {
                return Err(Problem::WrongCheckout);
            }
        }
        if self
            .files
            .iter()
            .any(|(path, stamp)| stamp_of(path) != *stamp)
        {
            return Err(Problem::Changed);
        }
        Ok(())
    }
}
