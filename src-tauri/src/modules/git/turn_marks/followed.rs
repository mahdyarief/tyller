use super::*;

fn worktree_ids(common: &Path) -> std::io::Result<BTreeSet<String>> {
    let missing = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let mut places = vec![common.to_path_buf()];
    match std::fs::read_dir(common.join("worktrees")) {
        Ok(entries) => {
            for entry in entries {
                places.push(entry?.path());
            }
        }
        Err(e) if missing(&e) => {}
        Err(e) => return Err(e),
    }
    let mut ids = BTreeSet::new();
    for place in places {
        match std::fs::read_to_string(place.join(WORKTREE_ID_FILE)) {
            Ok(id) => {
                ids.insert(id.trim().to_string());
            }
            Err(e) if missing(&e) => {}
            Err(e) => return Err(e),
        }
    }
    Ok(ids)
}

/// Whether turns are kept in the repository `folder` lies in. Asked at every
/// turn of every agent, so it reads one small file and starts no Git.
pub fn followed(folder: &Path) -> bool {
    switch(folder) == Some(true)
}

/// The switch of the repository `folder` lies in; nothing when never used.
pub fn switch(folder: &Path) -> Option<bool> {
    let dot = folder
        .ancestors()
        .map(|d| d.join(".git"))
        .find(|d| d.exists())?;
    let common = if dot.is_dir() {
        dot
    } else {
        // A linked worktree: `.git` names its directory, which names the shared one.
        let text = std::fs::read_to_string(&dot).ok()?;
        let dir = text.trim().strip_prefix("gitdir: ")?;
        let dir = dot.with_file_name("").join(dir);
        match std::fs::read_to_string(dir.join("commondir")) {
            Ok(common) => dir.join(common.trim()),
            Err(_) => dir,
        }
    };
    let text = std::fs::read_to_string(common.join(FOLLOWED_FILE)).ok()?;
    Some(text != OFF)
}

/// Keeps turns from now on, in every worktree of the repository.
pub fn follow(repo: &ResolvedGitDirectory) -> Result<()> {
    ensure_supported(repo)?;
    std::fs::write(common_dir(repo)?.join(FOLLOWED_FILE), "")?;
    Ok(())
}

pub fn unfollow(repo: &ResolvedGitDirectory) -> Result<()> {
    ensure_supported(repo)?;
    std::fs::write(common_dir(repo)?.join(FOLLOWED_FILE), OFF)?;
    Ok(())
}

/// Deletes every mark and saved copy, in every worktree of the repository.
pub fn forget(repo: &ResolvedGitDirectory) -> Result<()> {
    drop_marks(repo, |_| true)
}

/// Drops the marks of worktrees that no longer exist.
pub fn drop_orphans(repo: &ResolvedGitDirectory) -> Result<()> {
    let alive = worktree_ids(&common_dir(repo)?)?;
    drop_marks(repo, |id| !alive.contains(id))
}

fn drop_marks(repo: &ResolvedGitDirectory, unwanted: impl Fn(&str) -> bool) -> Result<()> {
    let output = run_ok(
        repo,
        os_args(["for-each-ref", "--format=%(refname)", PREFIX]),
        "git for-each-ref failed",
    )?;
    let listing = stdout_text(&output);
    if listing.is_empty() {
        return Ok(());
    }
    let mut script = String::new();
    for name in listing.lines() {
        let id = name.strip_prefix(PREFIX).unwrap_or_default();
        if is_valid_worktree_id(id) && unwanted(id) {
            script.push_str(&format!("delete {name}\n"));
        }
    }
    if script.is_empty() {
        return Ok(());
    }
    plumb_with_input(
        repo,
        &Admin::new(repo)?,
        os_args(["update-ref", "--stdin"]),
        script.into_bytes(),
        "git update-ref failed",
    )?;
    Ok(())
}
