use super::*;

/// Every way a run leaves the live list, without the allowed-active count.
pub(in super::super) fn leave_run_bare(
    live: &mut HashMap<String, Live>,
    tasks: &mut super::super::tasks::Tasks,
    exited: &mut Vec<Past>,
    tasklists: &mut super::super::tasks::TaskLists,
    run_id: &str,
    state: Option<&'static str>,
    coordinator_live: bool,
) {
    let Some(run) = live.remove(run_id) else {
        return;
    };
    let now = clock();
    let requested = state;
    let state = state.map(|s| {
        if s == "done" && run.report_state.as_deref() == Some("failed") {
            return "failed";
        }
        if s == super::super::tasks::STOPPED_BY_PERSON {
            "stopped"
        } else {
            s
        }
    });
    let state = state.unwrap_or_else(|| {
        if run.report_state.as_deref() == Some("failed") {
            "failed"
        } else if run.report.is_some() {
            "done"
        } else {
            "ended"
        }
    });
    tasks.finish(
        &run.space,
        super::super::tasks::Task::finished(run_id, &run, state, now),
    );
    tasks.ended_run(run_id, &run, requested, now);
    // Only the person can look at what Freebuff left: it has no session a
    // coordinator could continue or read.
    let needs_person = requested.is_none() && run.is_freebuff();
    let early =
        run.report.is_none() && now.saturating_sub(run.started_at) <= super::super::REACH_EARLY_MS;
    let notes = [
        needs_person.then(|| {
            if run.to_paste().is_some() {
                return "Its terminal closed before the prompt was pasted. Start it again."
                    .to_owned();
            }
            "Freebuff ended without a report. Check what it changed, or start it again.".to_owned()
        }),
        early.then(|| format!("Ended right after its start. It ran: {}", run.ran)),
    ];
    let ended = notes
        .into_iter()
        .flatten()
        .reduce(|told, ran| format!("{told} {ran}"));
    tasklists.run_exit(
        &run.space,
        run_id,
        &run.title,
        run.report_state.as_deref(),
        run.report.as_deref(),
        requested,
        ended,
        needs_person,
        coordinator_live,
        now,
    );
    let Some(past) = Past::of(run_id, &run).filter(|p| p.coordinator.is_some()) else {
        return;
    };
    remember(
        exited,
        Past {
            busy: false,
            settled: true,
            in_use: false,
            ..past
        },
    );
}

pub(super) fn remember(exited: &mut Vec<Past>, past: Past) {
    exited.retain(|p| {
        p.run != past.run
            && (p.recalled || past.recalled || p.space != past.space || p.name != past.name)
    });
    if exited.len() >= MAX_EXITED {
        exited.remove(0);
    }
    exited.push(past);
}

/// Every way a run leaves the live list: exit, stop, a follow-up that
/// replaces it, and runs a person controls.
#[allow(clippy::too_many_arguments)]
pub(in super::super) fn leave_run(
    live: &mut HashMap<String, Live>,
    tasks: &mut super::super::tasks::Tasks,
    exited: &mut Vec<Past>,
    tasklists: &mut super::super::tasks::TaskLists,
    coordinators: &mut HashMap<String, Coordinator>,
    run_id: &str,
    state: Option<&'static str>,
    coordinator_live: bool,
) {
    let started = live.get(run_id).map(|r| (r.allow_id, r.space.clone()));
    if let Some((Some(id), space)) = started {
        if let Some(allow) = coordinators
            .get_mut(&space)
            .and_then(|c| c.allow.as_mut())
            .filter(|a| a.id == id)
        {
            allow.active = allow.active.saturating_sub(1);
        }
    }
    leave_run_bare(
        live,
        tasks,
        exited,
        tasklists,
        run_id,
        state,
        coordinator_live,
    );
}
