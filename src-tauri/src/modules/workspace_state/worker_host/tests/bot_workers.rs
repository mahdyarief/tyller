use super::*;
use crate::modules::{
    pty::worker::{command_for, spawn_probe},
    workspace_state::coordinator_bot::SpaceKey,
};
use std::os::unix::fs::PermissionsExt;

#[test]
fn retries_launch_exactly_two_registered_fake_providers_on_distinct_tasks() {
    launch_workers(false);
}

#[test]
fn bot_workers_keep_their_owner_with_a_live_freebuff_terminal() {
    launch_workers(true);
}

fn launch_workers(with_terminal: bool) {
    let mut rig = AutoRig::new(Approval::Always);
    let root = rig.meta.root.as_deref().unwrap();
    let owner = Owner::Bot(
        SpaceKey {
            id: rig.space.clone(),
            root: root.into(),
        },
        rig.epoch,
    );
    let team = rig.team();
    let mut custom = vec![];
    for id in ["fake-one", "fake-two"] {
        let file = rig._dir.path().join(id);
        std::fs::write(
            &file,
            format!("#!/bin/sh\nprintf '%s\\n' '{id}' >> {id}.out\n"),
        )
        .unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o700)).unwrap();
        custom.push(json!({"id":id,"label":id,"command":file}));
    }
    rig.settings
        .apply_patch(
            json!({"cliAgents":{"stored":{"custom":custom}}})
                .as_object()
                .unwrap()
                .clone(),
        )
        .unwrap();
    let ptys = PtyState::default();
    let mut runs = vec![];
    {
        let mut host = rig.workers.lock().unwrap();
        if with_terminal {
            let terminal = host.coordinators.get_mut(&rig.space).unwrap();
            terminal.provider = Some("freebuff".into());
            assert!(terminal.live);
        } else {
            host.coordinators.clear();
        }
        host.bots.insert(
            rig.space.clone(),
            delegation::Board::new(owner.clone(), rig.epoch as u32),
        );
    }
    for id in ["fake-one", "fake-two"] {
        let args = json!({"name":id,"requestId":id,"provider":id,"brief":"Synthetic task","placement":"shared"});
        for _ in 0..2 {
            let mut host = rig.workers.lock().unwrap();
            let Workers {
                bots,
                auto_seq,
                tasklists,
                ..
            } = &mut *host;
            let b = bots.get_mut(&rig.space).unwrap();
            let mut start = None;
            b.once("agent_spawn", &args, |b| {
                let (task, _) = delegation::resolve_proposal_task(
                    tasklists,
                    b,
                    &rig.space,
                    "agent_spawn",
                    &args,
                    None,
                    clock(),
                )?
                .unwrap();
                let mut request = args.clone();
                request["task"] = json!(task);
                let reply = b.propose(&request, &team, &rig.settings)?;
                start = delegation::admit_auto(
                    b,
                    reply["proposalId"].as_str().unwrap(),
                    delegation::AdmitCtx {
                        op: "agent_spawn",
                        meta: &rig.meta,
                        team: &team,
                        settings: &rig.settings,
                        root,
                        space_id: &rig.space,
                        boot_id: "boot",
                        epoch: rig.epoch,
                        followup_ends_live: false,
                        followup_own: false,
                        verify: &|_, _| panic!("no terminal allowance"),
                        seq: auto_seq,
                    },
                    clock(),
                );
                Ok(reply)
            })
            .unwrap();
            drop(host);
            let Some(start) = start else { continue };
            assert_eq!(start.owner, owner);
            let outcome = auto_start_with(
                &rig.workers,
                &start,
                None,
                |s| rig.reserve_real(s),
                |s, approval| {
                    let mut host = rig.workers.lock().unwrap();
                    let session = desktop_session(&s.caller);
                    let members = std::slice::from_ref(&s.member);
                    let bound = host.review_owner(
                        &rig.space,
                        root,
                        rig.epoch,
                        &session,
                        members,
                        &s.request_id,
                        &team,
                        Some(s),
                        with_terminal.then_some(Owner::Terminal(2)),
                    )?;
                    assert_eq!(bound.as_ref(), Some(&owner));
                    let scope = ReviewScope {
                        root,
                        session: &session,
                        epoch: rig.epoch,
                        coordinator: bound,
                        cli: None,
                    };
                    let reviewed = review(&scope, &team, &rig.settings, members, &[])?;
                    assert_eq!(reviewed.digest, host.tickets[approval].digest);
                    let task = s.member.task.unwrap();
                    let cmd = command_for(&reviewed.launches[0], Path::new(root), None, None)?;
                    runs.push((task, id, spawn_probe(&ptys, task, task, cmd)));
                    Ok(json!({}))
                },
            );
            assert!(matches!(outcome, AutoResult::Started));
        }
    }
    assert_eq!(runs.len(), 2);
    assert_ne!(runs[0].0, runs[1].0);
    for (_, id, end) in runs {
        assert!(end.wait(std::time::Duration::from_secs(10)));
        assert_eq!(
            std::fs::read_to_string(Path::new(root).join(format!("{id}.out"))).unwrap(),
            format!("{id}\n")
        );
    }
}
