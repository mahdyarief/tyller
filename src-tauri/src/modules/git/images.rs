//! The old and the new picture of a changed image file, for the diff views.

use base64::{engine::general_purpose::STANDARD, Engine};
use serde::Serialize;

use super::errors::{GitError, Result};
use super::process::run_git_capped;
use super::types::{DEFAULT_TIMEOUT_SECS, MAX_FILE_BYTES};
use super::utils::ResolvedGitDirectory;
use crate::modules::workspace::backend_for;
use tyller_workspace_core::workspace::{EntryKind, ReadRequest};

/// A side is missing where the file was added or deleted.
#[derive(Debug, Clone, Default, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ImageSides {
    /// `data:` addresses.
    pub before: Option<String>,
    pub after: Option<String>,
    pub too_large: bool,
}

pub enum Source {
    /// `<object>:<path>`, as `git show` takes it.
    Object(String),
    /// The name of a working tree file, already confined to the repository.
    Disk(String),
}

/// SVG is text and has a text diff.
fn mime(path: &str) -> Option<&'static str> {
    let (_, extension) = path.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

/// `None` where `path` is no picture.
pub fn image_sides(
    repo: &ResolvedGitDirectory,
    path: &str,
    before: Source,
    after: Source,
) -> Result<Option<ImageSides>> {
    let Some(mime) = mime(path) else {
        return Ok(None);
    };
    let mut sides = ImageSides::default();
    let mut read = |source| -> Result<Option<String>> {
        let Some(bytes) = bytes(repo, source)? else {
            return Ok(None);
        };
        if bytes.len() as u64 > MAX_FILE_BYTES {
            sides.too_large = true;
            return Ok(None);
        }
        Ok(Some(format!(
            "data:{mime};base64,{}",
            STANDARD.encode(bytes)
        )))
    };
    let (before, after) = (read(before)?, read(after)?);
    (sides.before, sides.after) = (before, after);
    Ok(Some(sides))
}

/// At most one byte more than `MAX_FILE_BYTES`, which tells that it is too large.
fn bytes(repo: &ResolvedGitDirectory, source: Source) -> Result<Option<Vec<u8>>> {
    match source {
        Source::Object(spec) => {
            let output = run_git_capped(
                &repo.workspace,
                Some(&repo.git_path),
                ["show", "--no-textconv", &spec],
                DEFAULT_TIMEOUT_SECS,
                MAX_FILE_BYTES as usize + 1,
            )?;
            if output.timed_out {
                return Err(GitError::TimedOut("git show"));
            }
            let found = output.truncated || output.exit_code == Some(0);
            Ok(found.then_some(output.stdout))
        }
        Source::Disk(path) => {
            let files = backend_for(&repo.workspace);
            let path = format!("{}/{path}", repo.git_path);
            match files.symlink_metadata(&path) {
                Ok(meta) if meta.kind == EntryKind::File => {}
                Ok(_) => return Ok(None),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(e.into()),
            }
            // The backend reads one byte more than the limit.
            let request = ReadRequest {
                offset: 0,
                limit: MAX_FILE_BYTES,
            };
            Ok(Some(files.read(&path, request)?.bytes))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::review_page::{self, FileRequest, PageScope};
    use super::super::testutil::TestRepo;
    use super::super::{operations, types::MAX_FILE_BYTES};

    const OLD: &[u8] = b"\x89PNG\0old";
    const NEW: &[u8] = b"\x89PNG\0new";
    const OLD_URL: &str = "data:image/png;base64,iVBORwBvbGQ=";
    const NEW_URL: &str = "data:image/png;base64,iVBORwBuZXc=";

    #[test]
    fn a_changed_picture_has_both_sides_in_every_view() {
        let repo = TestRepo::new();
        repo.write_bytes("a.png", OLD);
        repo.commit_all("old");
        repo.write_bytes("a.png", NEW);

        let read = |staged| {
            operations::diff_content(
                &repo.registry,
                &repo.path(),
                "a.png",
                staged,
                None,
                &repo.ws,
            )
            .unwrap()
            .images
            .unwrap()
        };
        let sides = read(false);
        assert_eq!(sides.before.as_deref(), Some(OLD_URL));
        assert_eq!(sides.after.as_deref(), Some(NEW_URL));

        let page = review_page::page(
            &repo.registry,
            &repo.path(),
            &PageScope::Uncommitted,
            &repo.ws,
        )
        .unwrap()
        .0;
        let wanted = [FileRequest {
            path: "a.png".into(),
            old_path: None,
        }];
        let patch = review_page::files(
            &repo.registry,
            &repo.path(),
            &page.from,
            &page.to,
            &wanted,
            true,
        )
        .unwrap()
        .remove(0);
        assert_eq!(patch.images, Some(sides.clone()));

        repo.git(&["add", "."]);
        assert_eq!(read(true), sides);
        let sha = repo.commit_all("new");
        let commit = operations::commit_file_diff(
            &repo.registry,
            &repo.path(),
            &sha,
            "a.png",
            None,
            &repo.ws,
        )
        .unwrap();
        assert_eq!(commit.images, Some(sides));
    }

    #[test]
    fn an_added_picture_has_no_old_side_and_a_large_one_is_named() {
        let repo = TestRepo::new();
        repo.write_bytes("new.png", NEW);
        repo.write_bytes("large.png", &vec![0; MAX_FILE_BYTES as usize + 1]);
        repo.write_bytes("data.bin", NEW);
        let sha = repo.commit_all("add");
        let read = |path| {
            operations::commit_file_diff(&repo.registry, &repo.path(), &sha, path, None, &repo.ws)
                .unwrap()
                .images
        };
        let added = read("new.png").unwrap();
        assert_eq!(
            (added.before, added.after.as_deref()),
            (None, Some(NEW_URL))
        );
        let large = read("large.png").unwrap();
        assert!(large.too_large && large.after.is_none());
        assert_eq!(read("data.bin"), None);
    }
}
