use super::*;

pub(super) struct Index {
    pub(super) entries: HashMap<String, ObjectId>,
    pub(super) unmerged: HashSet<String>,
}

fn nul_list(paths: &[String]) -> Vec<u8> {
    paths
        .iter()
        .flat_map(|p| p.bytes().chain(std::iter::once(0)))
        .collect()
}

fn entries(listing: &[u8]) -> impl Iterator<Item = (Vec<String>, String)> + '_ {
    listing.split(|b| *b == 0).filter_map(|record| {
        let text = std::str::from_utf8(record).ok()?;
        let (meta, path) = text.split_once('\t')?;
        Some((
            meta.split(' ').map(str::to_string).collect(),
            path.to_string(),
        ))
    })
}

pub(super) fn read_index(repo: &ResolvedGitDirectory) -> Result<Index> {
    let output = run_git_with(
        &repo.workspace,
        Some(&repo.git_path),
        os_args(["ls-files", "--stage", "-z"]),
        DEFAULT_TIMEOUT_SECS,
        RunOptions {
            stdout_cap: 256 * 1024 * 1024,
            ..Default::default()
        },
    )?;
    ensure_success(&output, "git ls-files failed")?;
    if output.truncated {
        return Err(GitError::command("git ls-files", "the index is too large"));
    }
    let mut index = Index {
        entries: HashMap::new(),
        unmerged: HashSet::new(),
    };
    for (meta, path) in entries(&output.stdout) {
        if meta.get(2).is_some_and(|stage| stage != "0") {
            index.unmerged.insert(path);
        } else if let Some(id) = meta.get(1) {
            index.entries.insert(path, id.clone());
        }
    }
    Ok(index)
}

/// The blob of every one of `paths` in `tree`.
pub(super) fn tree_entries(
    repo: &ResolvedGitDirectory,
    tree: &str,
    paths: &HashSet<&str>,
) -> Result<HashMap<String, ObjectId>> {
    let mut args = os_args(["ls-tree", "-r", "-z", tree]);
    // A long list would not fit on a command line; the whole tree always does.
    if paths.len() <= 100 {
        args = os_args(["--literal-pathspecs", "ls-tree", "-r", "-z", tree, "--"]);
        args.extend(os_args(paths));
    }
    let output = run_git_with(
        &repo.workspace,
        Some(&repo.git_path),
        args,
        DEFAULT_TIMEOUT_SECS,
        RunOptions {
            stdout_cap: 256 * 1024 * 1024,
            ..Default::default()
        },
    )?;
    ensure_success(&output, "git ls-tree failed")?;
    Ok(entries(&output.stdout)
        .filter(|(_, path)| paths.contains(path.as_str()))
        .filter_map(|(meta, path)| Some((path, meta.get(2)?.clone())))
        .collect())
}

/// What an undo of `paths` may do to the index.
pub(super) enum Staged {
    /// Reset these to the last commit: they were staged exactly as the files are.
    Sync(Vec<String>),
    Refuse(UndoRefusal),
}

/// An index entry that is neither the last commit, nor the file, nor what comes
/// back exists nowhere else.
pub(super) fn check_index(
    repo: &ResolvedGitDirectory,
    current: &str,
    source: &str,
    paths: &[String],
) -> Result<Staged> {
    let index = read_index(repo)?;
    let conflict: Vec<String> = paths
        .iter()
        .filter(|p| index.unmerged.contains(*p))
        .cloned()
        .collect();
    if !conflict.is_empty() {
        return Ok(Staged::Refuse(UndoRefusal::Conflict { paths: conflict }));
    }
    let wanted: HashSet<&str> = paths.iter().map(String::as_str).collect();
    let head = match head_commit_opt(repo)? {
        Some(head) => tree_entries(repo, &head, &wanted)?,
        None => HashMap::new(),
    };
    let now = tree_entries(repo, current, &wanted)?;
    let back = tree_entries(repo, source, &wanted)?;
    let empty = run_ok(
        repo,
        os_args(["hash-object", "-t", "blob", "--stdin"]),
        "git hash-object failed",
    )
    .map(|o| super::super::plumbing::stdout_text(&o))?;
    let mut sync = Vec::new();
    let mut lost = Vec::new();
    for path in paths {
        let staged = index.entries.get(path);
        if staged == head.get(path) || (staged.is_some() && staged == back.get(path)) {
            continue;
        }
        if staged == now.get(path) || staged == Some(&empty) {
            sync.push(path.clone());
        } else if staged.is_some() {
            lost.push(path.clone());
        }
    }
    Ok(if lost.is_empty() {
        Staged::Sync(sync)
    } else {
        Staged::Refuse(UndoRefusal::Staged { paths: lost })
    })
}

pub(super) struct Plan {
    writes: Vec<String>,
    deletes: Vec<String>,
    pub(super) skipped: Vec<Skipped>,
    pub(super) changes: Vec<ChangedPath>,
}

impl Plan {
    pub(super) fn paths(&self) -> Vec<String> {
        let mut paths: Vec<String> = self.writes.iter().chain(&self.deletes).cloned().collect();
        paths.sort();
        paths.dedup();
        paths
    }
}

/// Whether two spellings of a name lead to one file, as on most Windows and
/// macOS disks. The file that goes away is then not in the way.
fn same_file(repo: &ResolvedGitDirectory, a: &str, b: &str) -> bool {
    let real = |path| std::fs::canonicalize(repo.local_path.join(path)).ok();
    real(a).is_some_and(|a| Some(a) == real(b))
}

/// What has to happen to the files for `current` to become `source`.
pub(super) fn plan(
    repo: &ResolvedGitDirectory,
    current: &Snap,
    source: &Snap,
    only: Option<&[String]>,
) -> Result<Plan> {
    let mut skipped = Vec::new();
    let changes: Vec<DiffFileSummary> = diff_trees(repo, &current.tree, &source.tree)?
        .into_iter()
        .filter(|c| only.is_none_or(|only| only.contains(&c.path)))
        .filter(|c| {
            let known = !current.lacks(&c.path) && !source.lacks(&c.path);
            if !known {
                skipped.push(Skipped {
                    path: c.path.clone(),
                    reason: "not-saved".into(),
                });
            }
            known
        })
        .collect();
    let mut wanted = plan_restore(&changes);
    skipped.append(&mut wanted.skipped);
    let here: HashSet<&str> = changes
        .iter()
        .filter(|c| c.status != FileStatus::Added)
        .map(|c| c.path.as_str())
        .collect();
    let leaving: HashMap<String, &str> = wanted
        .deletes
        .iter()
        .map(|path| (path.to_lowercase(), path.as_str()))
        .collect();
    // On disk but in no snapshot: an ignored file. It is never overwritten.
    wanted.writes.retain(|path| {
        let blocked = !here.contains(path.as_str())
            && std::fs::symlink_metadata(repo.local_path.join(path)).is_ok_and(|m| !m.is_dir())
            && !leaving
                .get(&path.to_lowercase())
                .is_some_and(|other| same_file(repo, path, other));
        if blocked {
            skipped.push(Skipped {
                path: path.clone(),
                reason: "ignored-file-in-the-way".into(),
            });
        }
        !blocked
    });
    let skip: HashSet<&str> = skipped.iter().map(|s| s.path.as_str()).collect();
    Ok(Plan {
        changes: changes
            .iter()
            .filter(|c| !skip.contains(c.path.as_str()))
            .map(|c| ChangedPath {
                path: c.path.clone(),
                status: c.status,
            })
            .collect(),
        writes: wanted.writes,
        deletes: wanted.deletes,
        skipped,
    })
}

pub(super) fn save(repo: &ResolvedGitDirectory, snap: &Snap, paths: &[String]) -> Result<u64> {
    turn_marks::update(repo, |book| {
        let id = book.next_id();
        book.safety.push(Safety {
            id,
            at: turn_marks::now_ms(),
            snap: snap.clone(),
            after: String::new(),
            paths: paths.to_vec(),
        });
        id
    })
    .map(|(_, id)| id)
}

/// Notes what the undo left behind, so undoing it can tell later edits apart.
pub(super) fn settle(repo: &ResolvedGitDirectory, id: u64) -> Result<bool> {
    let Freeze::Taken { snap, .. } = freeze(repo, LIMITS)? else {
        return Ok(false);
    };
    turn_marks::update(repo, |book| {
        if let Some(safety) = book.safety.iter_mut().find(|s| s.id == id) {
            safety.after = snap.tree.clone();
        }
    })?;
    Ok(true)
}

fn write_files(repo: &ResolvedGitDirectory, source: &str, plan: &mut Plan) -> Result<Vec<String>> {
    // The files are read into a private index before anything is removed.
    let staged = if plan.writes.is_empty() {
        None
    } else {
        let temp = TempIndex::empty(repo)?;
        let read = run_indexed(repo, &temp, os_args(["read-tree", source]), None)?;
        ensure_success(&read, "git read-tree failed")?;
        Some(temp)
    };
    let mut touched = Vec::new();
    for path in &plan.deletes {
        match remove_tracked_path(&repo.local_path, path) {
            Ok(true) => touched.push(path.clone()),
            Ok(false) => {}
            Err(reason) => plan.skipped.push(Skipped {
                path: path.clone(),
                reason,
            }),
        }
    }
    plan.writes.retain(|path| {
        let clear = way_is_clear(&repo.local_path, path);
        if !clear {
            plan.skipped.push(Skipped {
                path: path.clone(),
                reason: "ignored-file-in-the-way".into(),
            });
        }
        clear
    });
    if let Some(temp) = staged.filter(|_| !plan.writes.is_empty()) {
        let checkout = run_indexed(
            repo,
            &temp,
            os_args(["checkout-index", "-f", "-z", "--stdin"]),
            Some(nul_list(&plan.writes)),
        )?;
        ensure_success(&checkout, "git checkout-index failed")?;
        touched.extend(plan.writes.iter().cloned());
    }
    touched.sort();
    touched.dedup();
    Ok(touched)
}

/// Half an undo is worse than none: what a failed one already changed becomes
/// what it was. The saved copy is named when even that does not work.
fn put_back(repo: &ResolvedGitDirectory, saved: &Snap, paths: &[String]) -> Result<()> {
    let back = || -> Result<bool> {
        let Freeze::Taken { snap: now, .. } = freeze(repo, LIMITS)? else {
            return Ok(false);
        };
        let mut plan = plan(repo, &now, saved, Some(paths))?;
        write_files(repo, &saved.tree, &mut plan)?;
        Ok(plan.skipped.is_empty())
    };
    if matches!(back(), Ok(true)) {
        return Ok(());
    }
    Err(GitError::command(
        "undo",
        format!(
            "it stopped halfway. Your files from before are saved in Git as {}",
            saved.tree
        ),
    ))
}

pub(super) fn put(
    repo: &ResolvedGitDirectory,
    current: &Snap,
    source: &Snap,
    only: Option<&[String]>,
) -> Result<UndoOutcome> {
    let mut plan = plan(repo, current, source, only)?;
    let paths = plan.paths();
    let sync = match check_index(repo, &current.tree, &source.tree, &paths)? {
        Staged::Sync(sync) => sync,
        Staged::Refuse(refusal) => return Ok(UndoOutcome::refused(refusal)),
    };
    if paths.is_empty() {
        return Ok(UndoOutcome {
            done: true,
            skipped: plan.skipped,
            ..Default::default()
        });
    }
    let id = save(repo, current, &paths)?;
    let touched = match write_files(repo, &source.tree, &mut plan) {
        Ok(touched) => touched,
        Err(error) => {
            put_back(repo, current, &paths)?;
            return Err(error);
        }
    };
    let sync: Vec<String> = sync.into_iter().filter(|p| touched.contains(p)).collect();
    let synced = sync.is_empty() || sync_index_to_head(repo, &Admin::new(repo)?, &sync);
    let settled = settle(repo, id).unwrap_or(false);
    Ok(UndoOutcome {
        done: true,
        paths: touched,
        skipped: plan.skipped,
        undo: settled.then_some(id),
        staged_kept: !synced,
        refusal: None,
    })
}
