//! Approving a review: each member starts on its own.

use super::*;

pub(super) use super::continuation::Claimed;

/// Starts one member of an approved batch, or asks its old worker to end first.
pub(super) fn approve_member(
    admission: Admission<'_>,
    s: &mut Session,
    host: &mut Workers,
    mut response: Value,
    step: ApproveStep<'_>,
) -> Result<Value, String> {
    let Admission {
        app,
        req,
        meta,
        root,
        session,
        permissions,
        caller,
        view,
        team_path,
        cli,
        ..
    } = admission;
    let ApproveStep {
        request_id,
        approval_id,
        members,
        auto,
        i,
        count,
        replay,
        admitted,
        claimed,
    } = step;
    let service = app.state::<WorkspaceService>();
    let key = |id: &str| fingerprint((&session, &req.space_id, req.activation_epoch, id));
    if !permissions.allows(Permission::Assign) || !permissions.allows(Permission::Approve) {
        return Err("permission denied".into());
    }
    let key = key(request_id)?;
    let team = super::super::team_store::load(&team_path)?;
    let valid = host
        .coordinators
        .get(&req.space_id)
        .filter(|c| c.valid(app, &s.model, meta, &team));
    let terminal = valid.map(|c| Owner::Terminal(c.pty));
    let coordinator = host.review_owner(
        &req.space_id,
        root,
        req.activation_epoch,
        &session,
        members,
        request_id,
        &team,
        auto,
        terminal,
    )?;

    let scope = ReviewScope {
        space: &meta.name,
        root,
        session: &session,
        epoch: req.activation_epoch,
        coordinator: coordinator.clone(),
        cli,
    };
    let place = continuation::Place {
        model: &s.model,
        space: &req.space_id,
        root,
        epoch: req.activation_epoch,
        coordinator: coordinator.clone(),
    };
    let resumes = host.approval_resumes(approval_id, &place, members);
    let settings = agent_settings(app);
    let mut reviewed_now = review(&scope, &team, &settings, members, &resumes)?;
    let effective = reviewed_now.members.clone();
    let continues = reviewed_now.continues.clone();
    let digest = reviewed_now.digest.clone();
    let seats = host.seats(&place, members);
    // A tab that a person began to use since the review stays theirs.
    let reviewed = |i: usize| {
        host.tickets.get(approval_id).is_none_or(|t| {
            t.seats.get(i).and_then(Option::as_deref) == seats[i].as_ref().map(|p| p.run.as_str())
        })
    };
    let pending = host
        .tickets
        .get(approval_id)
        .is_some_and(Ticket::is_pending);
    if claimed.is_none() && (pending && !(0..members.len()).all(reviewed) || i > 0 && !reviewed(i))
    {
        return Err("stale_context".into());
    }
    if auto.is_some_and(|s| s.allow_id.is_some() || s.clean_only) {
        let ptys = app.state::<PtyState>();
        for (i, member) in members.iter().enumerate() {
            if !host.ends_live(member, continues[i], seats[i].as_ref()) {
                continue;
            }
            let Some(origin) = member.origin.as_deref() else {
                continue;
            };
            if host
                .live
                .get(origin)
                .is_some_and(|run| ptys.pane_target(run.pane, Some(run.pty)).is_some())
            {
                if let Some(t) = host.tickets.get_mut(approval_id) {
                    t.abandon_approval();
                }
                return Err("stale_context".into());
            }
        }
    }
    if pending || claimed.is_some() {
        let seat = match claimed.as_ref() {
            Some(c) => c.seat.as_ref().filter(|p| p.gives_tab(&s.model)),
            None => seats.first().and_then(Option::as_ref),
        };
        host.check_retry(&view, &effective, seat, auto.is_some(), claimed.is_some())?;
    }
    let requested_members = members;
    let members = &effective;
    let first = i == 0 && claimed.is_none();
    let person_start = auto.is_none();
    let closed_at_review = host
        .tickets
        .get(approval_id)
        .map(|ticket| ticket.task_closed.clone())
        .unwrap_or_default();
    let task_check = (|| -> Result<(), String> {
        for member in members.iter().skip(i) {
            if let Some(id) = member.task {
                host.tasklists.recall(&req.space_id, id)?;
            }
            host.tasklists.check_start_task(
                &req.space_id,
                member.task,
                person_start,
                Some(&closed_at_review),
            )?;
        }
        if i == 0 {
            let new_tasks = members
                .iter()
                .filter(|member| member.task.is_none())
                .count();
            host.tasklists.check_queue_room(&req.space_id, new_tasks)?;
        }
        Ok(())
    })();
    if let Err(error) = task_check {
        if first {
            if let Some(t) = host.tickets.get_mut(approval_id) {
                t.abandon_approval();
            }
        }
        return Err(error);
    }
    let ticket = host
        .tickets
        .get(approval_id)
        .ok_or_else(|| host.missing_review(approval_id))?;
    ticket.check_review(&key, &digest)?;
    let batch = ticket.batch.clone();
    let registry = app.state::<workspace::WorkspaceRegistry>();
    let placement = ticket.placements.get(i).ok_or("stale_context")?.clone();
    if pending || claimed.is_some() {
        let current = placement::review(
            Some(&registry),
            root,
            &req.space_id,
            &session,
            &members[i..],
            &host.tasklists,
        )?;
        check_placements(current, &ticket.placements[i..], auto)?;
    }
    if pending || i > 0 {
        placement.check_seat(seats[i].as_ref(), continues[i], host)?;
    }
    // The second pass, after the old process ended, is already begun.
    if first {
        let committed = host
            .tickets
            .get_mut(approval_id)
            .ok_or("stale_context")?
            .begin_approval()?;
        if committed {
            *replay = true;
            return Ok(response);
        }
    }
    // A tab that was closed while the old process ended is not reopened.
    let seat = match &*claimed {
        Some(claimed) => claimed.seat.clone(),
        None => seats[i].clone(),
    }
    .filter(|p| p.gives_tab(&s.model));
    let prepared = (|| -> Result<super::super::worker_tabs::StagedTab, String> {
        let member = batch.members.get(i).ok_or("missing member")?;
        let staged = match &seat {
            Some(p) => super::super::worker_tabs::again(&s.model, &req.space_id, p.tab, p.pane)?,
            None => super::super::worker_tabs::stage_at(
                &s.model,
                &req.space_id,
                &member.tab_name,
                Some(&member.provider),
                placement.path(),
            )?,
        };
        if dunce::canonicalize(root).ok().as_deref() != Some(Path::new(root))
            || !registry.is_authorized(Path::new(root))
        {
            return Err("workspace root is no longer authorized".into());
        }
        Ok(staged)
    })();
    let mut staged = match prepared {
        Ok(staged) => staged,
        Err(error) => {
            if first {
                if let Some(t) = host.tickets.get_mut(approval_id) {
                    t.abandon_approval();
                }
            }
            return Err(error);
        }
    };
    staged.root = placement.path().into();
    if first {
        if let Err(error) =
            host.registry
                .decide_approval(&view, approval_id, ApprovalDecision::Allow)
        {
            if let Some(t) = host.tickets.get_mut(approval_id) {
                t.abandon_approval();
            }
            return Err(failure(error));
        }
    }
    *admitted = Some((approval_id.clone(), batch.batch_id.clone()));
    let resume = resumes[i].as_deref();
    let begun = continuation::Begun::new(&s.path, coordinator.as_ref(), &members[i]);
    let ends = host.ends_live(&members[i], continues[i], seat.as_ref());
    if claimed.is_none() && (continues[i] || ends) {
        let ptys = app.state::<PtyState>();
        let stop = |pty| crate::modules::pty::worker::stop(app, &ptys, pty);
        let (pty, ended) = if continues[i] {
            host.claim(&view, &place, &members[i], resume, stop)
        } else {
            let run = members[i].origin.as_deref().ok_or("stale_context")?;
            host.vacate(&view, run, stop)
        }
        .inspect_err(|_| begun.undo())?;
        *claimed = Some(Claimed { pty, ended, seat });
        return Ok(response);
    }
    let old = claimed
        .as_ref()
        .map(|c| c.pty)
        .or(seat.as_ref().map(|p| p.pty));
    let mut closed = Vec::new();
    if let Some(old) = old {
        if continues[i] && resume.is_none_or(|id| continuation::open_elsewhere(&s.model, id, old)) {
            return Err(begun.stale());
        }
        // The old pane gives the session up, so its usage moves
        // to the new run and no restart resumes it there.
        closed = super::super::usage::replace_leaf_session(
            &mut staged.model,
            &s.path,
            old,
            None,
            host,
            super::super::usage::change_time(),
        )
        .unwrap_or_default();
        if seat.is_some() {
            staged.renew()?;
        }
    }
    let mut typing: Option<(String, u32, String)> = None;
    let attempt = (|| -> Result<(), String> {
        let member = batch.members.get(i).ok_or("missing member")?;
        let start = host
            .registry
            .begin_member(&view, &batch.batch_id, &member.member_id, |m| {
                m.fingerprint == member.fingerprint
            })
            .map_err(failure)?;
        let task = placement.ensure_task(&mut host.tasklists, &members[i])?;
        let assignment = placement.reserve(host, &registry, &start.run_id)?;
        let starting = start_facts::Starting {
            space: &req.space_id,
            epoch: req.activation_epoch,
            task,
            run: &start.run_id,
            origin: members[i].origin.as_deref(),
            checkout: Some(placement.summary("bound")),
            continues: continues[i],
        };
        reviewed_now.complete(i, host.start_facts(starting, &settings, team.sub_levels()));
        let (launch, brief) = (&reviewed_now.launches[i], &reviewed_now.members[i].brief);
        if !registry.is_authorized(&staged.root)
            || dunce::canonicalize(&staged.root).ok().as_ref() != Some(&staged.root)
        {
            return Err("stale_context".into());
        }
        let started = clock();
        let login = super::super::usage::next_login(&s.path, &members[i].provider, launch);
        let spawn = login.and_then(|login| {
            crate::modules::pty::worker::spawn_worker(
                app,
                meta.terminal_window(),
                staged.tab,
                staged.leaf,
                &staged.root,
                launch,
                login.as_ref(),
                None,
            )
        });
        let rollback = |pty: u32, target: Option<&Target>| {
            let ptys = app.state::<PtyState>();
            crate::modules::pty::worker::rollback(&ptys, pty, target);
        };
        let (spawn, ended) = match spawn {
            Ok((pty, ended)) => (Ok(pty), ended),
            Err(error) => (Err(error), Default::default()),
        };
        let outcome = match &spawn {
            Ok(pty) => SpawnOutcome::Started(SpawnBinding {
                pane_id: staged.leaf.to_string(),
                pty_instance_id: pty.to_string(),
                pty_generation: u64::from(*pty),
                boot_id: Some(req.boot_id.clone()),
                provider_session_id: None,
            }),
            Err(_) => SpawnOutcome::Failed,
        };
        let recorded =
            host.registry
                .finish_spawn(&view, &batch.batch_id, &member.member_id, outcome);
        let pty = match (spawn, recorded) {
            (Ok(pty), Ok(record)) if record.status == MemberStatus::Started => pty,
            (Ok(pty), other) => {
                rollback(pty, None);
                return Err(match other {
                    Ok(_) => "spawn_not_recorded".into(),
                    Err(error) => failure(error),
                });
            }
            (Err(error), _) => {
                if let Some(id) = &assignment {
                    placement.finish(&registry, id, &start.run_id, false)?;
                }
                return Err(error);
            }
        };
        // Publish a bound pane so a renderer attaches instead of opening a second shell.
        let ptys = app.state::<PtyState>();
        let target = match super::super::worker_tabs::bind(&mut staged, &req.space_id, pty)
            .and_then(|target| {
                ptys.record_workspace_target(target.clone())?;
                Ok(target)
            }) {
            Ok(target) => target,
            Err(error) => {
                let _ = host
                    .registry
                    .record_exit(&view, &start.run_id, &pty.to_string());
                rollback(pty, None);
                return Err(error);
            }
        };
        if let Some(id) = &assignment {
            if let Err(error) = placement.finish(&registry, id, &start.run_id, true) {
                let _ = host
                    .registry
                    .record_exit(&view, &start.run_id, &pty.to_string());
                rollback(pty, Some(&target));
                return Err(error);
            }
        }
        let before = view_bytes(&s.model);
        let original = std::mem::replace(&mut s.model, staged.model);
        let run_title = members[i]
            .title
            .clone()
            .unwrap_or_else(|| member.tab_name.clone());
        host.live.insert(
            start.run_id.clone(),
            Live {
                retry_of: members[i].retry_of.clone(),
                inbox: mailbox::Mailbox::default(),
                provider: members[i].provider.clone(),
                model: members[i].model.clone(),
                title: run_title,
                started_at: started,
                updated_at: started,
                report: None,
                report_state: None,
                artifact: None,
                brief: brief.clone(),
                paste: launch.manual.then(|| brief.clone()),
                handed: None,
                watched: false,
                output: Default::default(),
                wait: None,
                paste_state: launch.auto.then_some("typing"),
                coordinator: coordinator.clone(),
                owner_session: session.clone(),
                role: members[i].role.clone(),
                task_revision: 1,
                complete: false,
                talk: {
                    let mut talk = continuation::Talk::new(placement.path(), ended)
                        .run_by(&members[i].provider, launch);
                    talk.checkout = Some(placement::Summary {
                        approved_automatically: auto.is_some(),
                        ..placement.summary("bound")
                    });
                    talk
                },
                hands: Default::default(),
                continued: continues[i],
                space: req.space_id.clone(),
                tab: staged.tab,
                pane: staged.leaf,
                pty,
                name: seat.as_ref().map_or(&member.tab_name, |p| &p.name).clone(),
                revision: 1,
                manual: false,
                hidden: false,
                ran: launch.ran(brief),
                taken_over: false,
                epoch: req.activation_epoch,
                allow_id: auto.and_then(|s| s.allow_id),
                reach_tools: reviewed_now.tools.get(i).copied().unwrap_or(false),
                reach_since: started,
            },
        );
        if let Err(error) = s.commit_publish(
            &app.state::<StateStream>(),
            std::slice::from_ref(&req.space_id),
            &before,
        ) {
            s.model = original;
            host.live.remove(&start.run_id);
            let _ = host
                .registry
                .record_exit(&view, &start.run_id, &pty.to_string());
            rollback(pty, Some(&target));
            return Err(error);
        }
        host.tasks.touch(&req.space_id);
        host.tasklists.start_member(
            (&req.space_id, task),
            &start.run_id,
            &members[i],
            seat.as_ref().map_or(&member.tab_name, |p| &p.name),
            person_start,
        )?;
        super::super::coordinator_bot::delegation::approved(
            &s.path,
            coordinator.as_ref(),
            task,
            &start.run_id,
            person_start.then_some(caller),
            !person_start && team.approval_mode() == Approval::Always,
        );
        begun.started(task, &start.run_id);
        service.changed(s);
        host.claimed_started(&req.space_id, coordinator, &requested_members[i]);
        if let Some(t) = host.tickets.get_mut(approval_id) {
            t.commit_member(i + 1 == count);
        }
        if launch.auto {
            typing = Some((start.run_id.clone(), pty, brief.clone()));
        }
        Ok(())
    })();
    attempt.inspect_err(|_| begun.undo())?;
    if let Some((run_id, pty, text)) = typing {
        if !type_worker_brief(app, &req.space_id, &run_id, pty, text) {
            host.worker_typed(&req.space_id, &run_id, pty, TypeBrief::Stopped);
        }
    }
    *claimed = None;
    super::super::usage::record_changes(closed);
    response = host.snapshot(&view);
    Ok(response)
}
