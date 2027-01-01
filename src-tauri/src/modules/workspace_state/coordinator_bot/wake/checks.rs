//! Enrich snapshots only after releasing the writer and session. Local
//! capability says whether an explicit attempt is possible, never its outcome.
use super::*;

pub(super) fn readable(app: &AppHandle, c: &Context) -> bool {
    let action = ChatAction::ReadPull(PullAsk {
        task: 1,
        link: "#1".into(),
    });
    app.current(c, &action) && access::check(app, c, &action).is_ok()
}

pub(in super::super::super) fn describe(
    app: &AppHandle,
    c: &Context,
    wake: &mut WakeStatus,
) -> Result<(), String> {
    let (repo, available) = capability(app, &c.space.root);
    if !app.current(c, &ChatAction::Snapshot {}) {
        return Err(STALE.into());
    }
    let permitted = readable(app, c);
    wake.can_wait = Some(permitted && wake.can_wait == Some(true));
    wake.can_read_pull = Some(available && permitted);
    restrict(
        repo.as_deref(),
        wake.pull_reads.as_mut(),
        wake.pulls.as_mut(),
    );
    wake.pull_repo = repo;
    Ok(())
}

/// Never attach a previous remote's head to a bare number. Legacy URLs
/// identify their own repository, but remain explicitly stale.
pub(super) fn restrict(
    repo: Option<&str>,
    reads: Option<&mut Vec<PullRead>>,
    pulls: Option<&mut Vec<PullStatus>>,
) {
    let Some(reads) = reads else { return };
    reads.retain_mut(|row| {
        if let Some(old) = row.repo.as_deref() {
            if Some(old) == repo {
                return true;
            }
            if repo.is_some() {
                return false;
            }
        }
        if row.link.starts_with('#') {
            row.stale = true;
            row.last_success = None;
            row.repo = None;
        } else if let Some(here) = repo {
            return row
                .link
                .eq_ignore_ascii_case(&format!("https://{here}/pull/{}", row.number));
        }
        true
    });
    if let Some(pulls) = pulls {
        pulls.retain(|p| {
            reads.iter().any(|r| {
                r.task == p.task
                    && r.number == p.number
                    && r.link == p.link
                    && r.last_success == Some(p.at)
            })
        });
    }
}
