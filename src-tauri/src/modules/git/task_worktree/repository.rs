//! Whether a Space can hold isolated worktrees, and what to say when Git fails.
use super::*;

/// The context of messages written for the person, not by Git.
pub(super) const STALE: &str = "worktree";

/// `None` for a folder that is no repository. A damaged or unreadable `.git`
/// also makes Git say "not a git repository", and stays a failure.
pub(super) fn repository(
    registry: &WorkspaceRegistry,
    root: &str,
) -> Result<Option<ResolvedGitDirectory>> {
    match open(registry, root, &WorkspaceEnv::Local) {
        Err(GitError::CommandFailed { detail, .. })
            if detail.contains("not a git repository")
                && !placement::has_repository(Path::new(root))? =>
        {
            Ok(None)
        }
        opened => opened.map(Some),
    }
}

/// What the panel says about a failure. Git's own output goes to the log.
pub(super) fn plain(error: GitError) -> String {
    let raw = error.to_string();
    let denied = match &error {
        GitError::CommandFailed { context, .. } if *context == STALE => return raw,
        GitError::CommandFailed { detail, .. } => detail.contains("Permission denied"),
        GitError::Io(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
        GitError::Spawn(_) => false,
        _ => return raw,
    };
    log::warn!("listing worktrees: {raw}");
    if denied {
        "Tyller has no permission to read this Git repository.".into()
    } else if raw.contains("dubious ownership") {
        "Git does not trust this repository because another user owns its folder.".into()
    } else {
        "The worktrees could not be read. The log has the details.".into()
    }
}
