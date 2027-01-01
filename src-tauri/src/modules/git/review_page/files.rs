//! The patches of the files a review card shows.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::super::diff::{cap_lines, header_paths, parse_unified, DiffHunk, ParsedFileDiff};
use super::super::errors::{GitError, Result};
use super::super::images::{image_sides, ImageSides, Source};
use super::super::plumbing::open_worktree;
use super::super::process::{ensure_success, run_git_capped};
use super::super::review::MAX_DIFF_LINES;
use super::super::types::DEFAULT_TIMEOUT_SECS;
use super::super::utils::ResolvedGitDirectory;
use super::{object, patch_command};
use crate::modules::workspace::{WorkspaceEnv, WorkspaceRegistry};

const PATCH_CAP_BYTES: usize = 8 * 1024 * 1024;
const MAX_FILES_PER_READ: usize = 200;

#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileRequest {
    pub path: String,
    pub old_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FilePatch {
    pub path: String,
    pub hunks: Vec<DiffHunk>,
    pub truncated: bool,
    /// Both sides of a changed picture, when one file was asked for.
    #[specta(optional)]
    pub images: Option<ImageSides>,
}

fn section_name(section: &ParsedFileDiff) -> Option<String> {
    let (old, new) = header_paths(&section.header);
    new.or(old)
}

fn patches(
    repo: &ResolvedGitDirectory,
    from: &str,
    to: &str,
    files: &[(String, Option<String>)],
    spacing: bool,
) -> Result<Vec<FilePatch>> {
    let mut specs: Vec<String> = Vec::new();
    for (path, old) in files {
        specs.push(path.clone());
        specs.extend(old.clone());
    }
    let output = run_git_capped(
        &repo.workspace,
        Some(&repo.git_path),
        patch_command(from, to, &specs, spacing),
        DEFAULT_TIMEOUT_SECS,
        PATCH_CAP_BYTES,
    )?;
    if output.timed_out {
        return Err(GitError::TimedOut("git diff"));
    }
    if output.truncated && files.len() > 1 {
        let (left, right) = files.split_at(files.len() / 2);
        let mut found = patches(repo, from, to, left, spacing)?;
        found.extend(patches(repo, from, to, right, spacing)?);
        return Ok(found);
    }
    if !output.truncated {
        ensure_success(&output, "git diff failed")?;
    }
    let mut found: HashMap<String, (Vec<DiffHunk>, bool)> = HashMap::new();
    for section in parse_unified(&output.stdout) {
        if let Some(name) = section_name(&section) {
            let (hunks, cut) = found.entry(name).or_default();
            hunks.extend(section.hunks);
            *cut |= section.incomplete;
        }
    }
    Ok(files
        .iter()
        .map(|(path, _)| {
            let (mut hunks, cut) = found.remove(path).unwrap_or_default();
            let capped = cap_lines(&mut hunks, MAX_DIFF_LINES);
            FilePatch {
                path: path.clone(),
                hunks,
                truncated: cut || capped || output.truncated,
                images: None,
            }
        })
        .collect())
}

pub fn files(
    registry: &WorkspaceRegistry,
    root: &str,
    from: &str,
    to: &str,
    wanted: &[FileRequest],
    spacing: bool,
) -> Result<Vec<FilePatch>> {
    let repo = open_worktree(registry, root, &WorkspaceEnv::Local)?;
    let from = object(&repo, from)?;
    let to = object(&repo, to)?;
    let wanted: Vec<(String, Option<String>)> = wanted
        .iter()
        .take(MAX_FILES_PER_READ)
        .map(|file| (file.path.clone(), file.old_path.clone()))
        .filter(|(path, old)| {
            // Only names inside the two objects, and never read from the disk.
            let sound = |p: &str| !p.is_empty() && !p.contains('\0');
            sound(path) && old.as_deref().is_none_or(sound)
        })
        .collect();
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut found = patches(&repo, &from, &to, &wanted, spacing)?;
    // One at a time, so that a long list never carries many megabytes.
    if let ([(path, old)], [patch]) = (wanted.as_slice(), found.as_mut_slice()) {
        if patch.hunks.is_empty() {
            let side = |object: &str, path: &str| Source::Object(format!("{object}:{path}"));
            patch.images = image_sides(
                &repo,
                path,
                side(&from, old.as_deref().unwrap_or(path)),
                side(&to, path),
            )?;
        }
    }
    Ok(found)
}
