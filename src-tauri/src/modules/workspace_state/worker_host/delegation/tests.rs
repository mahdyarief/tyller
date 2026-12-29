use super::super::super::worker_roles::{Role, Skill};
use super::*;

#[test]
fn declining_needs_rights_and_a_declined_request_answers_declined() {
    let team = role_less_team();
    let mut c = bound(&model_on());
    let args = json!({"name":"qa","provider":"claude","brief":"one","requestId":"req"});
    let first = c.propose(&args, &team, &Settings::default()).unwrap();
    let id = first["proposalId"].as_str().unwrap().to_owned();
    let now = clock();
    assert_eq!(
        c.decline(std::slice::from_ref(&id), &team, now, Permissions::none())
            .err()
            .as_deref(),
        Some("permission denied")
    );
    assert_eq!(c.pending(&team, &Settings::default(), now).len(), 1);
    let allowed = Permissions::none()
        .allow(Permission::Assign)
        .allow(Permission::Approve);
    c.decline(std::slice::from_ref(&id), &team, now, allowed)
        .unwrap();
    assert_eq!(c.pending(&team, &Settings::default(), now).len(), 0);
    assert_eq!(
        c.propose(&args, &team, &Settings::default()).unwrap(),
        json!({"proposalId":id,"status":"declined"})
    );
    for changed in [
        json!({"name":"qa","provider":"claude","brief":"one","requestId":"req","title":"Other"}),
        json!({"name":"qa","provider":"claude","brief":"two","requestId":"req"}),
    ] {
        assert_eq!(
            c.propose(&changed, &team, &Settings::default())
                .unwrap_err(),
            "request_conflict"
        );
    }
}

#[test]
fn a_title_is_defaulted_from_the_brief_and_part_of_the_proposal() {
    let team = role_less_team();
    let mut c = bound(&model_on());
    let args =
        json!({"name":"qa","provider":"claude","brief":"first line\nsecond","requestId":"r"});
    let id = c.propose(&args, &team, &Settings::default()).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let member = c.claim(&[id], &team, clock()).unwrap().remove(0);
    assert_eq!(member.title.as_deref(), Some("first line"));
    assert!(member.brief.contains("first line"));

    let mut other = bound(&model_on());
    let mut titled =
        json!({"name":"qa","provider":"claude","brief":"b","requestId":"r","title":"One"});
    other.propose(&titled, &team, &Settings::default()).unwrap();
    titled["title"] = json!("Two");
    assert_eq!(
        other
            .propose(&titled, &team, &Settings::default())
            .unwrap_err(),
        "request_conflict"
    );
}

#[test]
fn retries_never_recreate_claimed_drafts() {
    let mut c = coordinator(4, true, 2);
    let team = role_less_team();
    let mut args = json!({"name":"qa","provider":"codex","brief":"test","requestId":"one"});
    let first = c.propose(&args, &team, &Settings::default()).unwrap();
    assert_eq!(
        first,
        c.propose(&args, &team, &Settings::default()).unwrap()
    );
    let key = first["proposalId"].as_str().unwrap().to_owned();
    assert_eq!(
        c.claim(&[key], &team, clock()).unwrap()[0].provider,
        "codex"
    );
    assert_eq!(
        c.propose(&args, &team, &Settings::default()).unwrap()["status"],
        "claimed"
    );
    args["brief"] = json!("different");
    assert_eq!(
        c.propose(&args, &team, &Settings::default()).unwrap_err(),
        "request_conflict"
    );
}
fn saved_team(path: &std::path::Path) -> Team {
    team_store::save(
        path,
        Team {
            mcp: true,
            skills: vec![Skill {
                id: "lint".into(),
                text: "run lint".into(),
            }],
            roles: vec![Role {
                id: "review".into(),
                provider: "codex".into(),
                instructions: "review code".into(),
                skills: vec!["lint".into()],
            }],
            ..Default::default()
        },
    )
    .unwrap()
}

pub(in super::super) fn coordinator(epoch: u32, live: bool, pty: u32) -> Coordinator {
    Coordinator {
        pane: 1,
        pty,
        tab: 3,
        epoch,
        board: crate::modules::workspace_state::worker_host::delegation::Board::terminal(
            pty, epoch,
        ),
        stops: HashMap::new(),
        live,
        name: "lead".into(),
        provider: None,
        model: None,
        started_at: 0,
        by_hand: false,
        reach_tools: false,
        ended_at: None,
        talk: Default::default(),
        paste: None,
        paste_state: None,
        ending_since: None,
    }
}

fn bound(model: &Workspace) -> Coordinator {
    coordinator(
        model.spaces()[0]
            .meta
            .orchestration
            .unwrap()
            .activation_epoch,
        true,
        2,
    )
}

fn toggle(model: &mut Workspace, enabled: bool) {
    let meta = &model.spaces()[0].meta;
    let (space_id, now) = (meta.id.clone(), meta.orchestration.unwrap_or_default());
    model
        .apply(
            WorkspaceCommand::SetOrchestration {
                space_id,
                enabled,
                expected_revision: now.revision,
                activation_epoch: now.activation_epoch,
            },
            2.0,
        )
        .unwrap();
}

fn model_on() -> Workspace {
    let mut model = Workspace::new();
    model
        .apply(
            WorkspaceCommand::CreateSpace {
                name: "A".into(),
                root: None,
                env: WorkspaceEnv::Local,
            },
            1.0,
        )
        .unwrap();
    toggle(&mut model, true);
    model
}

#[test]
fn off_and_on_again_never_revives_a_coordinator_binding() {
    let dir = tempfile::tempdir().unwrap();
    let team = saved_team(&dir.path().join("team.json"));
    let mut model = model_on();
    let old = bound(&model);
    assert!(old.settings_current(&model.spaces()[0].meta, &team));
    toggle(&mut model, false);
    assert!(!old.settings_current(&model.spaces()[0].meta, &team));
    toggle(&mut model, true);
    assert!(!old.settings_current(&model.spaces()[0].meta, &team));
    assert!(bound(&model).settings_current(&model.spaces()[0].meta, &team));
}

#[test]
fn role_edit_or_skill_removal_invalidates_older_proposals() {
    let edits: [fn(&mut Team); 2] = [
        |team| team.roles[0].instructions = "review tests".into(),
        |team| {
            team.roles[0].skills.clear();
            team.skills.clear();
        },
    ];
    for edit in edits {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let team = saved_team(&path);
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let mut old = bound(&model);
        let args = json!({"name":"qa","role":"review","brief":"test","requestId":"one"});
        let id = old.propose(&args, &team, &Settings::default()).unwrap()["proposalId"].clone();
        let ids = [id.as_str().unwrap().to_owned()];
        assert_eq!(old.pending(&team, &Settings::default(), clock()).len(), 1);

        let mut changed = team.clone();
        edit(&mut changed);
        team_store::save(&path, changed).unwrap();
        let reloaded = team_store::load(&path).unwrap();
        assert_eq!(reloaded.revision, team.revision + 1);
        // The coordinator stays bound; only what it asked for before is void.
        assert!(old.settings_current(meta, &reloaded));
        assert!(old
            .pending(&reloaded, &Settings::default(), clock())
            .is_empty());
        assert_eq!(
            old.claim(&ids, &reloaded, clock()).err().as_deref(),
            Some("expired")
        );
    }
}

#[test]
fn saved_settings_keep_a_proposal_without_a_role_on_the_page() {
    let mut team = role_less_team();
    let mut c = bound(&model_on());
    let id = propose_named(&mut c, &team, "a");
    let reviewed = propose_named(&mut c, &team, "b");
    c.claim(std::slice::from_ref(&reviewed), &team, clock())
        .unwrap();
    team.revision += 1;
    c.settings_changed();
    assert_eq!(
        c.pending(&team, &Settings::default(), clock())[0]["id"],
        json!(id)
    );
    assert!(!c.proposals.contains_key(&reviewed));
    assert!(c.claim(&[id], &team, clock()).is_ok());
}

#[test]
fn provider_change_keeps_the_role() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("team.json");
    let team = saved_team(&path);
    let model = model_on();
    let args = json!({"name":"qa","role":"review","brief":"test","requestId":"one"});
    let proposed = |team: &Team| {
        let mut c = bound(&model);
        let id = c.propose(&args, team, &Settings::default()).unwrap()["proposalId"].clone();
        c.claim(&[id.as_str().unwrap().into()], team, clock())
            .unwrap()
            .remove(0)
    };
    let before = proposed(&team);

    let mut changed = team.clone();
    changed.roles[0].provider = "claude".into();
    let changed = team_store::save(&path, changed).unwrap();
    assert_eq!(
        changed.roles[0],
        Role {
            provider: "claude".into(),
            ..team.roles[0].clone()
        }
    );
    let after = proposed(&changed);
    assert_eq!(
        (before.provider.as_str(), after.provider.as_str()),
        ("codex", "claude")
    );
    assert_eq!(before.role, after.role);
    assert_eq!(
        team_store::compose(&changed, &[before]).err().as_deref(),
        Some("provider_mismatch")
    );
}

pub(in super::super) fn role_less_team() -> Team {
    Team {
        mcp: true,
        approval: Some(Approval::Ask),
        ..Default::default()
    }
}

pub(in super::super) fn stop_for(run: &str, r: &Live, until: u64) -> Stop {
    Stop {
        run: run.into(),
        name: r.name.clone(),
        revision: r.revision,
        until,
    }
}

pub(in super::super) fn propose_named(c: &mut Coordinator, team: &Team, name: &str) -> String {
    let args = json!({"name":name,"provider":"claude","brief":"test","requestId":name});
    c.propose(&args, team, &Settings::default()).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .into()
}

#[test]
fn group_claim_is_all_or_nothing_and_keeps_the_requested_order() {
    let team = role_less_team();
    let mut c = bound(&model_on());
    let [a, b, d] = ["a", "b", "d"].map(|n| propose_named(&mut c, &team, n));
    let now = clock();
    for bad in [vec![], vec![a.clone(), a.clone()], vec![a.clone(); 4]] {
        assert_eq!(
            c.claim(&bad, &team, now).err().as_deref(),
            Some("invalid_params")
        );
    }
    let missing = [a.clone(), "gone".into()];
    assert_eq!(
        c.claim(&missing, &team, now).err().as_deref(),
        Some("expired")
    );
    assert_eq!(c.pending(&team, &Settings::default(), now).len(), 3);
    let names: Vec<_> = c
        .claim(&[b.clone(), a.clone()], &team, now)
        .unwrap()
        .into_iter()
        .map(|m| m.tab_name)
        .collect();
    assert_eq!(names, ["b", "a"]);
    let taken = [d.clone(), a];
    assert_eq!(
        c.claim(&taken, &team, now).err().as_deref(),
        Some("already claimed")
    );
    assert_eq!(
        c.pending(&team, &Settings::default(), now)[0]["id"],
        json!(d)
    );
}

#[test]
fn proposals_live_a_day_a_review_ten_minutes_and_the_queue_holds_sixteen() {
    let team = role_less_team();
    let mut c = bound(&model_on());
    let id = propose_named(&mut c, &team, "w0");
    let made = c.proposals[&id].until - PROPOSAL_TTL_MS;
    assert_eq!((PROPOSAL_TTL_MS, REVIEW_TTL_MS), (86_400_000, 600_000));
    assert_eq!(
        c.pending(&team, &Settings::default(), made + 86_399_999)
            .len(),
        1
    );
    assert!(c
        .claim(std::slice::from_ref(&id), &team, made + 86_400_000)
        .is_err());
    // A review that nobody finished does not keep the coordinator waiting for a day.
    c.claim(std::slice::from_ref(&id), &team, made).unwrap();
    assert_eq!(c.proposals[&id].until, made + REVIEW_TTL_MS);
    for i in 1..16 {
        propose_named(&mut c, &team, &format!("w{i}"));
    }
    let args = json!({"name":"x","provider":"claude","brief":"test","requestId":"x"});
    assert_eq!(
        c.propose(&args, &team, &Settings::default()).unwrap_err(),
        "queue_full"
    );
}

#[test]
fn a_follow_up_of_an_old_run_with_a_role_keeps_that_role() {
    let team = saved_team(&tempfile::tempdir().unwrap().path().join("team.json"));
    let mut c = bound(&model_on());
    let run = Live {
        role: Some("review".into()),
        ..super::super::tests::live("space")
    };
    let args = json!({"name":"tab","brief":"next","requestId":"one"});
    let past = continuation::Past::of("run", &run).unwrap();
    let request = follow_up(&past, "agent_assign", &args, "tab");
    let id = c.propose(&request, &team, &Settings::default()).unwrap()["proposalId"].clone();
    let member = c
        .claim(&[id.as_str().unwrap().into()], &team, clock())
        .unwrap()
        .remove(0);
    assert_eq!(member.role.as_deref(), Some("review"));
    let brief = &team_store::compose(&team, &[member]).unwrap()[0].brief;
    assert!(
        brief.contains("review code") && brief.contains("run lint"),
        "{brief}"
    );
}

#[test]
fn a_provider_is_required_and_an_old_role_must_still_match_it() {
    let mut team = saved_team(&tempfile::tempdir().unwrap().path().join("team.json"));
    team.models = vec![super::super::super::worker_roles::AllowedModel {
        provider: "codex".into(),
        model: "gpt-5".into(),
    }];
    let mut c = bound(&model_on());
    for (extra, expected) in [
        (
            json!({}),
            "unknown_agent:provider is required. Agents turned on: claude, codex, antigravity, \
             pi, opencode, grok, freebuff (the person pastes its task, no setting changes that), \
             openclaude, commandcode, kilo.",
        ),
        (json!({"role":"gone"}), "unknown_role"),
        (
            json!({"role":"review","provider":"claude"}),
            "provider_mismatch",
        ),
        (
            json!({"role":"review","model":"gpt-6"}),
            "model_not_allowed",
        ),
        (
            json!({"provider":"codex","model":"--yolo"}),
            "invalid_params",
        ),
    ] {
        let mut args = json!({"name":"qa","brief":"test","requestId":"one"});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert_eq!(
            c.propose(&args, &team, &Settings::default()).unwrap_err(),
            expected,
            "{extra}"
        );
    }
    let args =
        json!({"name":"qa","role":"review","model":"gpt-5","brief":"test","requestId":"one"});
    c.propose(&args, &team, &Settings::default()).unwrap();
    let member = &c.pending(&team, &Settings::default(), clock())[0]["member"];
    assert_eq!(
        (&member["provider"], &member["model"]),
        (&json!("codex"), &json!("gpt-5"))
    );
}

#[test]
fn a_listed_run_tells_when_its_terminal_printed_and_keeps_its_status() {
    let run = super::super::tests::live("space");
    let plain = public_run("run", &run, &Settings::default());
    let mut row = plain.clone();
    add_output(&mut row, None, false);
    assert_eq!(row, plain);
    add_output(&mut row, Some(7), true);
    assert_eq!(
        (&row["lastOutputAt"], &row["quiet"]),
        (&json!(7), &json!(true))
    );
    assert_eq!(row["status"], plain["status"]);
}

#[test]
fn assign_without_a_role_reuses_the_provider_and_only_proposes() {
    let team = role_less_team();
    let mut c = bound(&model_on());
    let mut run = super::super::tests::live("space");
    run.role = None;
    run.model = Some("gpt-5".into());
    assert_eq!(
        public_run("run", &run, &Settings::default())["model"],
        "gpt-5"
    );
    for (provider, ran, told) in [
        ("freebuff", "agent", true),
        ("mine", "/bin/freebuff-auth run auto", true),
        ("codex", "codex", false),
    ] {
        let waiting = Live {
            provider: provider.into(),
            ran: ran.into(),
            paste: Some("do it".into()),
            ..super::super::tests::live("space")
        };
        let shown = public_run("r", &waiting, &Settings::default());
        assert_eq!(shown["note"].is_string(), told, "{ran}");
    }
    assert!(public_run("run", &run, &Settings::default())
        .get("artifact")
        .is_none());
    let path = Some("out/a.md".to_owned());
    run.set_report(
        "done",
        Some(mailbox::ResultRef {
            root: "/private/root".into(),
            path,
        }),
    );
    let shown = public_run("run", &run, &Settings::default());
    assert_eq!(
        (&shown["artifact"], &shown["report"]),
        (&json!("out/a.md"), &json!("done"))
    );
    assert!(!shown.to_string().contains("/private/root"));
    for op in ["agent_assign", "task_create"] {
        let args = json!({"name":"tab","brief":"next","requestId":op});
        let request = follow_up(
            &continuation::Past::of("run", &run).unwrap(),
            op,
            &args,
            "tab-next",
        );
        assert_eq!(
            c.propose(&request, &team, &Settings::default()).unwrap()["status"],
            "pending_review"
        );
    }
    for p in c.pending(&team, &Settings::default(), clock()) {
        assert_eq!(p["member"]["provider"], "codex");
        assert_eq!(p["member"]["model"], "gpt-5");
        assert_eq!(p["member"]["tabName"], "tab-next");
        assert_eq!(p["member"]["role"], Value::Null);
    }
}

fn full_perms() -> Permissions {
    Permissions::none()
        .allow(Permission::Assign)
        .allow(Permission::Approve)
        .allow(Permission::Takeover)
        .allow(Permission::Stop)
}

fn test_allowance(
    settings: &Settings,
    team: &Team,
    provider: &str,
    at_once: u32,
    total: u32,
) -> allow::Allowance {
    allow::Allowance {
        id: 1,
        providers: vec![(
            provider.to_owned(),
            allow::provider_key(settings, provider).unwrap(),
        )],
        team_revision: team.revision,
        root: String::new(),
        at_once,
        total,
        used: 0,
        active: 0,
        caller: allow::CallerProof::Desktop("main".into()),
        session: "sess".into(),
        rights: full_perms(),
    }
}

#[allow(clippy::too_many_arguments)]
fn admit(
    c: &mut Coordinator,
    id: &str,
    team: &Team,
    settings: &Settings,
    meta: &SpaceMeta,
    epoch: u64,
    followup_ends_live: bool,
    followup_own: bool,
    seq: &mut u64,
) -> Option<PendingStart> {
    let verify = |_: &allow::CallerProof, _: &SpaceMeta| Ok(("sess".to_owned(), full_perms()));
    admit_auto(
        c,
        id,
        AdmitCtx {
            op: "agent_spawn",
            meta,
            team,
            settings,
            root: meta.root.as_deref().unwrap_or_default(),
            space_id: &meta.id,
            boot_id: "boot",
            epoch,
            followup_ends_live,
            followup_own,
            verify: &verify,
            seq,
        },
        clock(),
    )
}

fn test_allowance_with_model(
    settings: &Settings,
    team: &Team,
    provider: &str,
    model: Option<&str>,
    at_once: u32,
    total: u32,
) -> allow::Allowance {
    allow::Allowance {
        providers: vec![allow::allows_model_entry(settings, provider, model).unwrap()],
        ..test_allowance(settings, team, provider, at_once, total)
    }
}

#[test]
fn another_model_asks_and_the_same_model_starts() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let team = role_less_team();
    let model = model_on();
    let meta = &model.spaces()[0].meta;
    let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
    c.allow = Some(test_allowance_with_model(
        &settings,
        &team,
        "codex",
        Some("gpt-5"),
        3,
        10,
    ));
    let mut seq = 0;
    let ask = |c: &mut Coordinator, name: &str, model: Value| {
        c.propose(
            &json!({"name":name,"provider":"codex","model":model,"brief":"b","requestId":name}),
            &team,
            &settings,
        )
        .unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let other = ask(&mut c, "other", json!("gpt-6"));
    assert!(admit(&mut c, &other, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
    assert!(c.proposals[&other].member.is_some(), "asks");
    let none = ask(&mut c, "none", Value::Null);
    assert!(admit(&mut c, &none, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
    assert!(
        c.proposals[&none].member.is_some(),
        "none where one was shown asks"
    );
    let same = ask(&mut c, "same", json!("gpt-5"));
    assert!(admit(&mut c, &same, &team, &settings, meta, epoch, false, false, &mut seq).is_some());

    // An allowance shown with no model does not cover a named model either.
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
    c.allow = Some(test_allowance_with_model(
        &settings, &team, "codex", None, 3, 10,
    ));
    let named = ask(&mut c, "named", json!("gpt-5"));
    assert!(admit(&mut c, &named, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
    let plain = ask(&mut c, "plain", Value::Null);
    assert!(admit(&mut c, &plain, &team, &settings, meta, epoch, false, false, &mut seq).is_some());
}

#[test]
fn allowance_remembers_each_allowed_provider_model_pair() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let member = |model: Option<&str>| Member {
        provider: "codex".into(),
        model: model.map(str::to_owned),
        tab_name: "a".into(),
        ..Default::default()
    };
    let shown = super::super::super::worker_request::display_command(&settings, "codex").unwrap();
    let ids = vec!["p1".into(), "p2".into(), "p3".into()];
    let commands = vec![shown.clone(), shown.clone(), shown];
    let members = [member(Some("gpt-5")), member(None), member(Some("gpt-5"))];
    let allowed = allow::allow_providers(
        &ids,
        &commands,
        &[&members[0], &members[1], &members[2]],
        &settings,
    )
    .unwrap();
    assert_eq!(
        allowed.len(),
        2,
        "the same provider and model is stored once"
    );
    assert!(allowed
        .iter()
        .any(|(p, k)| p == "codex" && allow::decode_model(k) == Some("gpt-5")));
    assert!(allowed
        .iter()
        .any(|(p, k)| p == "codex" && allow::decode_model(k).is_none()));
}

#[test]
fn repeated_third_request_answers_claimed_before_capacity() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let team = role_less_team();
    let model = model_on();
    let meta = &model.spaces()[0].meta;
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
    let args = json!({"name":"third","provider":"codex","brief":"b","requestId":"third"});
    let (first, fresh) = c.submit_agent(&args, &team, &settings, || None).unwrap();
    assert_eq!(first["status"], "pending_review");
    assert!(fresh);
    let id = first["proposalId"].as_str().unwrap().to_owned();
    c.claim(std::slice::from_ref(&id), &team, clock()).unwrap();
    let (again, fresh) = c
        .submit_agent(&args, &team, &settings, || {
            panic!("a known request must be answered before capacity is checked")
        })
        .unwrap();
    assert_eq!(again["status"], "claimed");
    assert!(!fresh);
    let changed = json!({"name":"third","provider":"codex","brief":"other","requestId":"third"});
    assert_eq!(
        c.submit_agent(&changed, &team, &settings, || {
            panic!("a conflicting request is answered before capacity is checked")
        })
        .unwrap_err(),
        "request_conflict"
    );
    let fourth = json!({"name":"fourth","provider":"codex","brief":"b","requestId":"fourth"});
    let (limit, fresh) = c
        .submit_agent(&fourth, &team, &settings, || {
            Some(allow::limit_reached(true, None))
        })
        .unwrap();
    assert_eq!(limit["status"], "limit_reached");
    assert_eq!(limit["advice"], allow::limit_reached(true, None)["advice"]);
    assert!(!fresh);
    assert!(!c.proposals.contains_key(&c.proposal_id(&fourth).unwrap()));
}

#[test]
fn a_started_request_id_keeps_answering_claimed_after_expiry_and_save() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let team = role_less_team();
    let mut c = bound(&model_on());
    let args = json!({"name":"a","provider":"claude","brief":"b","requestId":"r"});
    let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let digest = c.proposals[&id].digest.clone();
    c.remember_started(&id, &digest);
    c.proposals.get_mut(&id).unwrap().until = 0;
    assert_eq!(
        c.propose(&args, &team, &settings).unwrap(),
        json!({"proposalId": id, "status": "claimed"})
    );
    let changed = json!({"name":"a","provider":"claude","brief":"other","requestId":"r"});
    assert_eq!(
        c.propose(&changed, &team, &settings).unwrap_err(),
        "request_conflict"
    );
    // Saving settings clears proposals but not started request ids.
    c.cancel_proposals();
    assert_eq!(
        c.propose(&args, &team, &settings).unwrap(),
        json!({"proposalId": id, "status": "claimed"})
    );
}

#[test]
fn session_allowance_admits_with_its_caller_and_stops_at_each_limit() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let team = role_less_team();
    let model = model_on();
    let meta = &model.spaces()[0].meta;
    let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
    c.allow = Some(test_allowance(&settings, &team, "codex", 1, 10));
    let mut seq = 0;
    let ask = |c: &mut Coordinator, name: &str, req: &str| {
        c.propose(
            &json!({"name":name,"provider":"codex","brief":"b","requestId":req}),
            &team,
            &settings,
        )
        .unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let a = ask(&mut c, "a", "a");
    let b = ask(&mut c, "b", "b");
    let started = admit(
        &mut c, &a, &team, &settings, meta, epoch, false, false, &mut seq,
    )
    .expect("first fits atOnce 1");
    assert_eq!(started.allow_id, Some(1));
    assert!(matches!(&started.caller, Caller::Desktop(label) if label == "main"));
    assert!(c.proposals[&a].member.is_none(), "claimed");
    let allow = c.allow.as_ref().unwrap();
    assert_eq!((allow.used, allow.active), (1, 1));
    // A second proposal at once cannot pass atOnce.
    assert!(admit(&mut c, &b, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
    assert!(
        c.proposals[&b].member.is_some(),
        "stays an ordinary proposal"
    );
    assert_eq!(c.allow.as_ref().unwrap().used, 1);

    // The active count goes down when its run leaves, never used.
    let mut live = HashMap::new();
    let mut run = super::super::tests::live(&meta.id);
    run.allow_id = Some(1);
    live.insert("r".into(), run);
    let mut tasks = tasks::Tasks::default();
    let mut tasklists = tasks::TaskLists::default();
    let mut exited = Vec::new();
    let mut coords = HashMap::new();
    coords.insert(meta.id.clone(), c);
    continuation::leave_run(
        &mut live,
        &mut tasks,
        &mut exited,
        &mut tasklists,
        &mut coords,
        "r",
        Some("stopped"),
        false,
    );
    let c = coords.get_mut(&meta.id).unwrap();
    assert_eq!(c.allow.as_ref().unwrap().active, 0);
    assert_eq!(c.allow.as_ref().unwrap().used, 1);
    assert!(admit(c, &b, &team, &settings, meta, epoch, false, false, &mut seq).is_some());

    // total reached: the next stays a proposal.
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
    c.allow = Some(test_allowance(&settings, &team, "codex", 3, 1));
    let t1 = ask(&mut c, "t1", "t1");
    let t2 = ask(&mut c, "t2", "t2");
    assert!(admit(&mut c, &t1, &team, &settings, meta, epoch, false, false, &mut seq).is_some());
    assert!(admit(&mut c, &t2, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
    assert!(c.proposals[&t2].member.is_some());
    assert_eq!(c.allow.as_ref().unwrap().used, 1);
}

#[test]
fn allowance_fit_refuses_other_agent_role_skills_and_live_followup() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let mut team = role_less_team();
    team.roles.push(Role {
        id: "review".into(),
        provider: "codex".into(),
        ..Default::default()
    });
    let model = model_on();
    let meta = &model.spaces()[0].meta;
    let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
    let mut seq = 0;
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
    c.allow = Some(test_allowance(&settings, &team, "codex", 3, 10));
    let propose = |c: &mut Coordinator, args: Value| {
        c.propose(&args, &team, &settings).unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let other = propose(
        &mut c,
        json!({"name":"o","provider":"claude","brief":"b","requestId":"o"}),
    );
    assert!(admit(&mut c, &other, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
    assert!(c.proposals[&other].member.is_some());
    let role = propose(
        &mut c,
        json!({"name":"r","role":"review","brief":"b","requestId":"r"}),
    );
    assert!(admit(&mut c, &role, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
    let plain = propose(
        &mut c,
        json!({"name":"p","provider":"codex","brief":"b","requestId":"p"}),
    );
    c.proposals
        .get_mut(&plain)
        .unwrap()
        .member
        .as_mut()
        .unwrap()
        .skills = vec!["lint".into()];
    assert!(admit(&mut c, &plain, &team, &settings, meta, epoch, false, false, &mut seq).is_none());
    c.proposals
        .get_mut(&plain)
        .unwrap()
        .member
        .as_mut()
        .unwrap()
        .skills
        .clear();
    assert!(admit(&mut c, &plain, &team, &settings, meta, epoch, true, false, &mut seq).is_none());
    assert!(admit(&mut c, &plain, &team, &settings, meta, epoch, false, false, &mut seq).is_some());
}

#[test]
fn allowance_ends_on_team_root_command_mode_caller_and_rights() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let changed = super::super::super::worker_request::tests::settings("--yolo");
    let team = role_less_team();
    let model = model_on();
    let meta = &model.spaces()[0].meta;
    let allowance = test_allowance(&settings, &team, "codex", 3, 10);
    let ok = |_: &allow::CallerProof, _: &SpaceMeta| Ok(("sess".to_owned(), full_perms()));
    assert!(allowance.check(meta, &team, &settings, "", &ok).is_ok());
    let mut team_v = team.clone();
    team_v.revision = 1;
    let revision_changed =
        |_: &allow::CallerProof, _: &SpaceMeta| Ok(("sess".to_owned(), full_perms()));
    assert_eq!(
        allowance
            .check(meta, &team_v, &settings, "", &revision_changed)
            .err()
            .as_deref(),
        Some("team_revision")
    );
    let other_root = |_: &allow::CallerProof, _: &SpaceMeta| Ok(("sess".to_owned(), full_perms()));
    assert_eq!(
        allowance
            .check(meta, &team, &settings, "/other", &other_root)
            .err()
            .as_deref(),
        Some("root")
    );
    let changed_command =
        |_: &allow::CallerProof, _: &SpaceMeta| Ok(("sess".to_owned(), full_perms()));
    assert_eq!(
        allowance
            .check(meta, &team, &changed, "", &changed_command)
            .err()
            .as_deref(),
        Some("provider_command")
    );
    let mut always = team.clone();
    always.approval = Some(Approval::Always);
    let always_check =
        |_: &allow::CallerProof, _: &SpaceMeta| Ok(("sess".to_owned(), full_perms()));
    assert_eq!(
        allowance
            .check(meta, &always, &settings, "", &always_check)
            .err()
            .as_deref(),
        Some("approval_mode")
    );
    let other_session =
        |_: &allow::CallerProof, _: &SpaceMeta| Ok(("other".to_owned(), full_perms()));
    assert_eq!(
        allowance
            .check(meta, &team, &settings, "", &other_session)
            .err()
            .as_deref(),
        Some("caller_session")
    );
    let lost_rights = |_: &allow::CallerProof, _: &SpaceMeta| {
        let p = Permissions::none()
            .allow(Permission::Assign)
            .allow(Permission::Approve);
        Ok(("sess".to_owned(), p))
    };
    assert_eq!(
        allowance
            .check(meta, &team, &settings, "", &lost_rights)
            .err()
            .as_deref(),
        Some("caller_rights")
    );
    let revoked = |_: &allow::CallerProof, _: &SpaceMeta| Err("not granted".to_owned());
    assert_eq!(
        allowance
            .check(meta, &team, &settings, "", &revoked)
            .err()
            .as_deref(),
        Some("caller")
    );

    // A failed validation ends the allowance and leaves the proposal open.
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
    c.allow = Some(test_allowance(&settings, &team, "codex", 3, 10));
    let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
    let id = c
        .propose(
            &json!({"name":"a","provider":"codex","brief":"b","requestId":"a"}),
            &team,
            &settings,
        )
        .unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut seq = 0;
    let verify = |_: &allow::CallerProof, _: &SpaceMeta| Err("revoked".to_owned());
    assert!(admit_auto(
        &mut c,
        &id,
        AdmitCtx {
            op: "agent_spawn",
            meta,
            team: &team,
            settings: &settings,
            root: "",
            space_id: &meta.id,
            boot_id: "boot",
            epoch,
            followup_ends_live: false,
            followup_own: false,
            verify: &verify,
            seq: &mut seq,
        },
        clock(),
    )
    .is_none());
    assert!(c.allow.is_none(), "revoked caller ends the allowance");
    assert!(
        c.proposals[&id].member.is_some(),
        "stays an ordinary proposal"
    );
}

#[test]
fn always_admits_its_own_workers_and_follow_ups_and_asks_for_a_person_worker() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let team = Team {
        mcp: true,
        approval: Some(Approval::Always),
        ..Default::default()
    };
    let model = model_on();
    let meta = &model.spaces()[0].meta;
    let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
    let host_session = Caller::host_session(meta).unwrap();
    let mut seq = 0;
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
    let spawn = c
        .propose(
            &json!({"name":"a","provider":"codex","brief":"b","requestId":"a"}),
            &team,
            &settings,
        )
        .unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = admit(
        &mut c, &spawn, &team, &settings, meta, epoch, false, false, &mut seq,
    )
    .expect("always starts a new worker");
    assert_eq!(started.allow_id, None);
    assert!(matches!(&started.caller, Caller::Desktop(label) if label.starts_with("host:")));

    // A follow-up to its own host-started worker starts; a person's does not.
    let follow = c
        .propose(
            &json!({"name":"a-next","provider":"codex","brief":"next","requestId":"next","origin":"run-1"}),
            &team,
            &settings,
        )
        .unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
    assert!(
        admit(&mut c, &follow, &team, &settings, meta, epoch, false, false, &mut seq).is_none()
    );
    assert!(c.proposals[&follow].member.is_some());
    assert!(admit(&mut c, &follow, &team, &settings, meta, epoch, true, true, &mut seq).is_some());

    // Stops: always only for a worker this host started itself, never for ask.
    let mut run = super::super::tests::live(&meta.id);
    run.coordinator = Some(Owner::Terminal(2));
    run.epoch = epoch;
    run.owner_session = host_session.clone();
    assert!(allow::auto_stop(
        Approval::Always,
        &run,
        &Owner::Terminal(2),
        &meta.id,
        epoch,
        &host_session
    ));
    assert!(!allow::auto_stop(
        Approval::Ask,
        &run,
        &Owner::Terminal(2),
        &meta.id,
        epoch,
        &host_session
    ));
    run.owner_session = "person".into();
    assert!(!allow::auto_stop(
        Approval::Always,
        &run,
        &Owner::Terminal(2),
        &meta.id,
        epoch,
        &host_session
    ));
    run.owner_session = host_session.clone();
    run.manual = true;
    assert!(!allow::auto_stop(
        Approval::Always,
        &run,
        &Owner::Terminal(2),
        &meta.id,
        epoch,
        &host_session
    ));
}

#[test]
fn whether_a_worker_is_own_is_decided_from_the_run() {
    let mut run = super::super::tests::live("space");
    run.coordinator = Some(Owner::Terminal(2));
    run.epoch = 5;
    run.owner_session = "person".into();
    assert!(!allow::own_worker(
        &run,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    assert!(!allow::auto_stop(
        Approval::Always,
        &run,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    run.owner_session = "host-session".into();
    assert!(allow::own_worker(
        &run,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    assert!(allow::auto_stop(
        Approval::Always,
        &run,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    let mut live_run = super::super::tests::live("space");
    live_run.coordinator = Some(Owner::Terminal(2));
    live_run.epoch = 5;
    live_run.owner_session = "host-session".into();
    let mut live = HashMap::new();
    live.insert("r".into(), live_run);
    assert!(!allow::finished_own(
        &live,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    live.get_mut("r").unwrap().complete = true;
    assert!(allow::finished_own(
        &live,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    live.get_mut("r").unwrap().complete = false;
    live.get_mut("r").unwrap().report = Some("done".into());
    assert!(allow::finished_own(
        &live,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    live.get_mut("r").unwrap().taken_over = true;
    assert!(!allow::finished_own(
        &live,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    // A taken-over worker that was returned still never counts as own.
    let mut pre = super::super::tests::live("space");
    pre.coordinator = Some(Owner::Terminal(2));
    pre.epoch = 5;
    pre.owner_session = "host-session".into();
    pre.manual = false;
    pre.taken_over = true;
    assert!(!allow::own_worker(
        &pre,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    assert!(!allow::auto_stop(
        Approval::Always,
        &pre,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    assert!(!continuation::Past::of("run", &pre)
        .unwrap()
        .own_for("host-session"));
}

#[test]
fn started_request_ids_are_bounded_dropping_the_oldest() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let team = role_less_team();
    let mut c = bound(&model_on());
    let mut entries = Vec::new();
    for i in 0..65 {
        let request = json!({
            "name":"a","provider":"claude","brief":format!("b{i}"),
            "requestId":format!("r{i}")
        });
        let id = c.proposal_id(&request).unwrap();
        c.propose(&request, &team, &settings).unwrap();
        let digest = c.proposals[&id].digest.clone();
        c.proposals.remove(&id);
        c.remember_started(&id, &digest);
        entries.push((request, id));
    }
    let (oldest, _) = &entries[0];
    assert!(
        c.known_request(oldest, &team, clock()).is_none(),
        "the oldest dropped"
    );
    assert_eq!(
        c.propose(oldest, &team, &settings).unwrap()["status"],
        "pending_review"
    );
    let (kept, kept_id) = &entries[1];
    assert_eq!(
        c.known_request(kept, &team, clock()).as_deref(),
        Some(kept_id.as_str())
    );
    assert_eq!(
        c.propose(kept, &team, &settings).unwrap()["status"],
        "claimed"
    );
    let changed = json!({
        "name":"a","provider":"claude","brief":"different","requestId":"r1"
    });
    assert_eq!(
        c.propose(&changed, &team, &settings).unwrap_err(),
        "request_conflict"
    );
}

#[test]
fn back_to_ask_waits_when_there_is_no_allowance_and_another_space_has_none() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    for approval in [None, Some(Approval::Ask)] {
        let team = Team {
            mcp: true,
            approval,
            ..Default::default()
        };
        let model = model_on();
        let meta = &model.spaces()[0].meta;
        let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
        let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, 2);
        c.allow = None;
        let id = c
            .propose(
                &json!({"name":"a","provider":"codex","brief":"b","requestId":"a"}),
                &team,
                &settings,
            )
            .unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
        let mut seq = 0;
        let started = admit(
            &mut c, &id, &team, &settings, meta, epoch, false, false, &mut seq,
        );
        assert_eq!(started.is_some(), approval.is_none());
        assert_eq!(c.proposals[&id].member.is_some(), approval.is_some());
    }
    // An allowance in one coordinator never covers another Space's coordinator.
    let team = role_less_team();
    let model = model_on();
    let epoch = u64::from(
        model.spaces()[0]
            .meta
            .orchestration
            .unwrap()
            .activation_epoch,
    );
    let mut a = coordinator(
        model.spaces()[0]
            .meta
            .orchestration
            .unwrap()
            .activation_epoch,
        true,
        2,
    );
    a.allow = Some(test_allowance(&settings, &team, "codex", 3, 10));
    let mut b = coordinator(
        model.spaces()[0]
            .meta
            .orchestration
            .unwrap()
            .activation_epoch,
        true,
        9,
    );
    assert!(b.allow.is_none());
    let id = b
        .propose(
            &json!({"name":"b","provider":"codex","brief":"b","requestId":"b"}),
            &team,
            &settings,
        )
        .unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut seq = 0;
    assert!(admit(
        &mut b,
        &id,
        &team,
        &settings,
        &model.spaces()[0].meta,
        epoch,
        false,
        false,
        &mut seq
    )
    .is_none());
    assert!(a.allow.is_some());
}

#[test]
fn a_fifth_worker_is_refused_while_four_run() {
    let model = model_on();
    let meta = &model.spaces()[0].meta;
    let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
    let mut live = HashMap::new();
    for i in 0..4 {
        let mut run = super::super::tests::live(&meta.id);
        run.coordinator = Some(Owner::Terminal(2));
        run.epoch = epoch;
        run.revision = i;
        live.insert(format!("r{i}"), run);
    }
    assert!(allow::at_capacity(&live, &meta.id, epoch));
    let limited = allow::limit_reached(false, None);
    assert_eq!(limited["status"], "limit_reached");
    assert!(limited["advice"]
        .as_str()
        .unwrap()
        .contains("tyller agent wait"));
    assert!(!limited["advice"]
        .as_str()
        .unwrap()
        .contains("same program with `agent stop"));
    live.get_mut("r0").unwrap().complete = true;
    assert!(
        allow::at_capacity(&live, &meta.id, epoch),
        "a completed worker that is still open holds its slot"
    );
    live.remove("r0");
    assert!(!allow::at_capacity(&live, &meta.id, epoch));
}

#[test]
fn limit_advice_names_the_stop_command_when_a_finished_worker_holds_a_slot() {
    let limited = allow::limit_reached(true, None);
    let advice = limited["advice"].as_str().unwrap();
    assert_eq!(limited["status"], "limit_reached");
    assert!(
        advice.contains("same program with `agent stop --tab"),
        "{advice}"
    );
    assert!(advice.contains("try again"), "{advice}");
    let waiting = allow::limit_reached(false, None);
    assert_eq!(
        waiting["advice"],
        "Four workers are already running. Use agent_wait, or run `tyller agent wait` on the command line, and try again."
    );
    assert!(advice.contains("use agent_stop"));
    let command = advice
        .split('`')
        .nth(3)
        .expect("the advised command is quoted");
    let mut args = serde_json::Map::new();
    let mut parts = command.split_whitespace();
    assert_eq!(
        (parts.next(), parts.next()),
        (Some("agent"), Some("stop")),
        "{command}"
    );
    while let Some(flag) = parts.next() {
        let value = parts.next().expect("a flag has a value");
        let key = match flag {
            "--tab" => "name",
            "--request-id" => "requestId",
            other => panic!("unexpected flag {other} in {command}"),
        };
        assert!(args.insert(key.into(), json!(value)).is_none(), "{command}");
    }
    assert!(
        tyller_control_protocol::public::agents::validate("agent_stop", Value::Object(args))
            .is_ok(),
        "the CLI must accept the advice: {command}"
    );
}

#[test]
fn a_question_worker_does_not_hold_a_finished_slot() {
    let mut run = super::super::tests::live("space");
    run.coordinator = Some(Owner::Terminal(2));
    run.epoch = 5;
    run.owner_session = "host-session".into();
    run.set_report_state("need an answer", None, Some("question"));
    let mut live = HashMap::new();
    live.insert("r".into(), run);
    assert!(!allow::finished_own(
        &live,
        &Owner::Terminal(2),
        "space",
        5,
        "host-session"
    ));
    assert_eq!(
        allow::limit_reached(false, None)["advice"],
        "Four workers are already running. Use agent_wait, or run `tyller agent wait` on the command line, and try again."
    );
}

#[test]
fn agents_see_the_report_state_and_a_proposal_until_it_starts() {
    let mut run = super::super::tests::live("space");
    assert!(public_run("r", &run, &Settings::default())
        .get("reportState")
        .is_none());
    run.set_report_state("half way", None, None);
    assert!(!run.has_reported());
    assert!(
        public_run("r", &run, &Settings::default())
            .get("reportState")
            .is_none(),
        "progress is not done"
    );
    run.set_report_state("finished", None, Some("done"));
    // From here task_send refuses, because nobody reads the inbox.
    assert!(run.has_reported());
    assert_eq!(
        public_run("r", &run, &Settings::default())["reportState"],
        "done"
    );

    let team = role_less_team();
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let mut c = bound(&model_on());
    let mut lists = tasks::TaskLists::default();
    let id = lists.create("space", "Fix", "", clock()).unwrap().id;
    let shown = |c: &Coordinator, now: u64| {
        tasks::agent_list_json("space", &lists, &HashMap::new(), Some(c), now)["tasks"][0]
            ["proposed"]
            .clone()
    };
    assert_eq!(shown(&c, clock()), Value::Null);
    let args = json!({"name":"a","provider":"claude","brief":"b","requestId":"r1","task":id});
    let proposal = c.propose(&args, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(shown(&c, clock()), true);
    assert_eq!(
        shown(&c, clock() + PROPOSAL_TTL_MS + 1),
        Value::Null,
        "an expired proposal waits for nobody"
    );
    let claimed = c.claim(&[proposal], &team, clock()).unwrap();
    assert_eq!(
        shown(&c, clock()),
        true,
        "still open in the person's review"
    );
    assert!(c.claimed_started(&claimed[0]));
    assert_eq!(shown(&c, clock()), Value::Null);
}

#[test]
fn two_equal_claims_are_each_remembered_once() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let team = role_less_team();
    let mut c = bound(&model_on());
    let first = json!({"name":"a","provider":"claude","brief":"b","requestId":"r1"});
    let second = json!({"name":"a","provider":"claude","brief":"b","requestId":"r2"});
    let id1 = c.propose(&first, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let id2 = c.propose(&second, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let claimed = c
        .claim(&[id1.clone(), id2.clone()], &team, clock())
        .unwrap();
    assert!(c.claimed_started(&claimed[0]));
    assert!(c.claimed_started(&claimed[1]));
    c.cancel_proposals();
    for args in [&first, &second] {
        assert_eq!(
            c.propose(args, &team, &settings).unwrap()["status"],
            "claimed"
        );
    }

    let third = json!({"name":"a","provider":"claude","brief":"b","requestId":"r3"});
    let fourth = json!({"name":"a","provider":"claude","brief":"b","requestId":"r4"});
    let id3 = c.propose(&third, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let id4 = c.propose(&fourth, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let claimed = c.claim(&[id3, id4], &team, clock()).unwrap();
    assert!(c.claimed_started(&claimed[0]));
    c.cancel_proposals();
    let statuses = [
        c.propose(&third, &team, &settings).unwrap()["status"].clone(),
        c.propose(&fourth, &team, &settings).unwrap()["status"].clone(),
    ];
    assert!(statuses.contains(&json!("claimed")), "{statuses:?}");
    assert!(statuses.contains(&json!("pending_review")), "{statuses:?}");
}

#[test]
fn a_claimed_request_is_remembered_only_when_its_worker_starts() {
    let settings = super::super::super::worker_request::tests::settings("--safe");
    let team = role_less_team();
    let mut c = bound(&model_on());
    let args = json!({"name":"a","provider":"claude","brief":"b","requestId":"r"});
    let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let member = c
        .claim(std::slice::from_ref(&id), &team, clock())
        .unwrap()
        .remove(0);
    // Saving settings or expiry leaves nothing remembered: ask again.
    c.cancel_proposals();
    assert_eq!(
        c.propose(&args, &team, &settings).unwrap()["status"],
        "pending_review"
    );
    // Claim again and let the review expire: still nothing remembered.
    let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    c.claim(std::slice::from_ref(&id), &team, clock()).unwrap();
    c.proposals.get_mut(&id).unwrap().until = 0;
    assert_eq!(
        c.propose(&args, &team, &settings).unwrap()["status"],
        "pending_review"
    );

    // An edited task does not match the claim and remembers nothing either.
    let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let claimed = c.claim(&[id], &team, clock()).unwrap().remove(0);
    let mut edited = claimed.clone();
    edited.brief = "other".into();
    assert!(!c.claimed_started(&edited));
    c.cancel_proposals();
    assert_eq!(
        c.propose(&args, &team, &settings).unwrap()["status"],
        "pending_review"
    );

    // A worker of the claim started: the request answers claimed after both.
    let id = c.propose(&args, &team, &settings).unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let claimed = c
        .claim(std::slice::from_ref(&id), &team, clock())
        .unwrap()
        .remove(0);
    assert!(c.claimed_started(&claimed));
    c.cancel_proposals();
    assert_eq!(
        c.propose(&args, &team, &settings).unwrap(),
        json!({"proposalId": id, "status": "claimed"})
    );
    let changed = json!({"name":"a","provider":"claude","brief":"other","requestId":"r"});
    assert_eq!(
        c.propose(&changed, &team, &settings).unwrap_err(),
        "request_conflict"
    );
    assert_eq!(member.tab_name, claimed.tab_name);
}

#[test]
fn a_proposed_follow_up_lists_exactly_what_reserve_will_answer() {
    use crate::modules::pty::worker::Ended;
    let dir = tempfile::tempdir().unwrap();
    let program = dir
        .path()
        .join(if cfg!(windows) { "codex.exe" } else { "codex" });
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let mut settings = Settings::default();
    let patch = json!({"cliAgents":{"stored":{"overrides":{
        "codex":{"command":format!("'{}' --search", program.display())}}}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    let team = role_less_team();
    let model = model_on();
    let meta = &model.spaces()[0].meta;
    let space = meta.id.clone();
    let root = meta.root.clone().unwrap_or_default();
    let epoch = u64::from(meta.orchestration.unwrap().activation_epoch);
    let pty = 2;
    let mut host = Workers::default();
    let mut c = coordinator(meta.orchestration.unwrap().activation_epoch, true, pty);
    c.talk = continuation::Talk::new(&root, Ended::fake(false));
    let mut run = super::super::tests::live(&space);
    run.coordinator = Some(Owner::Terminal(pty));
    run.owner_session = "sess".into();
    run.provider = "codex".into();
    run.name = "alpha".into();
    run.report = Some("done".into());
    run.epoch = epoch;
    run.talk = continuation::Talk::new(&root, Ended::fake(true));
    run.talk.seen("sess-1");
    host.live.insert("run-1".into(), run);
    let id = c
        .propose(
            &json!({"name":"alpha-next","provider":"codex","brief":"next","requestId":"req","origin":"run-1"}),
            &team,
            &settings,
        )
        .unwrap()["proposalId"]
            .as_str()
            .unwrap()
            .to_owned();
    let place = continuation::Place {
        model: &model,
        space: &space,
        root: &root,
        epoch,
        coordinator: Some(Owner::Terminal(pty)),
    };
    let member = c.proposals[&id].member.clone().unwrap();
    let reserve_view = |host: &Workers| {
        let resumes = host.resumes(&place, std::slice::from_ref(&member));
        let scope = ReviewScope {
            root: &root,
            session: "doc",
            epoch,
            coordinator: Some(Owner::Terminal(pty)),
            cli: Some("/opt/tyller-cli"),
        };
        let reviewed = review(
            &scope,
            &team,
            &settings,
            std::slice::from_ref(&member),
            &resumes,
        )
        .unwrap();
        member_view(
            host,
            &settings,
            &member,
            resumes[0].as_deref(),
            reviewed.members[0].title.as_deref(),
            reviewed.tools[0],
            host.seats(&place, std::slice::from_ref(&member))[0].as_ref(),
        )
    };
    let fields = [
        "provider",
        "model",
        "command",
        "title",
        "brief",
        "role",
        "skills",
        "taskSkills",
        "conversation",
        "previous",
        "sameTab",
        "tools",
    ];
    let listed = |host: &Workers| {
        host.pending_view(
            &place,
            &c,
            &team,
            &settings,
            clock(),
            Some("/opt/tyller-cli"),
        )[0]["member"]
            .clone()
    };
    let list_continued = listed(&host);
    let reserved_continued = reserve_view(&host);
    for field in fields {
        assert_eq!(
            list_continued.get(field),
            reserved_continued.get(field),
            "{field}"
        );
    }
    assert_eq!(list_continued["conversation"], "continues");
    assert_eq!(list_continued["previous"], "alpha");
    assert_eq!(
        list_continued["tools"], true,
        "a continued member also gets the tools"
    );

    // The old conversation is no longer available: both recompute to "new",
    // and the earlier list differs from the new reserve reply.
    host.live.get_mut("run-1").unwrap().talk.lose();
    let list_new = listed(&host);
    let reserved_new = reserve_view(&host);
    for field in fields {
        assert_eq!(list_new.get(field), reserved_new.get(field), "{field}");
    }
    assert_eq!(list_new["conversation"], "new");
    assert!(list_new.get("previous").is_none());
    assert_ne!(list_continued["conversation"], reserved_new["conversation"]);
}

#[test]
fn a_free_worker_is_offered_before_a_second_one_is_made() {
    use super::super::tests::live;
    let c = coordinator(5, true, 2);
    let worker = |change: &dyn Fn(&mut Live)| {
        let mut run = Live {
            coordinator: Some(Owner::Terminal(2)),
            name: "alpha".into(),
            ..live("space")
        };
        run.talk =
            continuation::Talk::new("/root", crate::modules::pty::worker::Ended::fake(false));
        run.set_report_state("done", None, Some("done"));
        change(&mut run);
        run
    };
    let find = |runs: Vec<Live>, c: &Coordinator, model, host: Option<&str>| {
        let live: HashMap<_, _> = runs
            .into_iter()
            .enumerate()
            .map(|(i, r)| (format!("r{i}"), r))
            .collect();
        free_worker(&live, c, "space", 5, "/root", ("codex", model), host).map(|r| r.name.clone())
    };
    assert_eq!(
        find(vec![worker(&|_| {})], &c, None, None).as_deref(),
        Some("alpha")
    );
    assert!(
        find(
            vec![worker(&|r| {
                r.report_state = None;
                r.complete = true;
            })],
            &c,
            None,
            None
        )
        .is_some(),
        "a completed worker is free too"
    );
    type Case<'a> = (&'a str, &'a dyn Fn(&mut Live));
    let refused: [Case; 14] = [
        ("still running", &|r| {
            r.report = None;
            r.report_state = None;
        }),
        ("only progress", &|r| r.report_state = None),
        ("asking", &|r| r.report_state = Some("question".into())),
        ("failed", &|r| r.report_state = Some("failed".into())),
        ("failed and completed", &|r| {
            r.report_state = Some("failed".into());
            r.complete = true;
        }),
        ("taken over", &|r| {
            r.manual = true;
            r.taken_over = true;
        }),
        ("returned after a takeover", &|r| r.taken_over = true),
        ("a person types there", &|r| {
            r.hands.typed_at = r.hands.reported_at + 1
        }),
        ("another agent", &|r| r.provider = "claude".into()),
        ("another model", &|r| r.model = Some("gpt-5".into())),
        ("another folder", &|r| r.talk = Default::default()),
        ("another Space", &|r| r.space = "other".into()),
        ("another activation", &|r| r.epoch = 6),
        ("another coordinator, or a person's worker", &|r| {
            r.coordinator = Some(Owner::Terminal(3))
        }),
    ];
    for (why, change) in refused {
        assert_eq!(find(vec![worker(change)], &c, None, None), None, "{why}");
    }
    assert_eq!(find(vec![worker(&|_| {})], &c, Some("gpt-5"), None), None);
    // "Always" starts a next task by itself only for Tyller's own worker.
    assert_eq!(find(vec![worker(&|_| {})], &c, None, Some("host")), None);
    assert!(find(vec![worker(&|_| {})], &c, None, Some("sess")).is_some());
    let late = worker(&|r| {
        r.name = "beta".into();
        r.updated_at += 9;
    });
    assert_eq!(
        find(vec![worker(&|_| {}), late], &c, None, None).as_deref(),
        Some("beta")
    );
    assert_eq!(
        find(Vec::new(), &c, None, None),
        None,
        "nothing is left after a restart"
    );

    // A next task already waits for it, so more work needs another worker.
    let mut c = bound(&model_on());
    let args = json!({"name":"alpha","provider":"codex","brief":"b","requestId":"q","origin":"r0"});
    c.propose(&args, &role_less_team(), &Settings::default())
        .unwrap();
    let pty = c.pty;
    assert_eq!(
        find(
            vec![worker(&|r| r.coordinator = Some(Owner::Terminal(pty)))],
            &c,
            None,
            None
        ),
        None
    );

    let answer = worker_free(&worker(&|_| {}), Some("/opt/tyller cli"));
    assert_eq!(
        (&answer["status"], &answer["name"]),
        (&json!("worker_free"), &json!("alpha"))
    );
    let advice = answer["advice"].as_str().unwrap();
    for part in [
        "agent_assign",
        "`\"/opt/tyller cli\" agent assign --tab \"alpha\"",
        "newWorker",
        "--new-worker",
    ] {
        assert!(advice.contains(part), "{part}: {advice}");
    }
}

#[test]
fn a_next_task_for_no_worker_is_answered_with_the_command_that_starts_one() {
    let (mut c, mut team, settings) = (bound(&model_on()), role_less_team(), Settings::default());
    let ask = |name: &str| json!({"name":name,"brief":"b","requestId":"r-1","task":3});
    assert_eq!(
        no_worker(
            &ask("opencode"),
            &c,
            &team,
            &settings,
            Some("/opt/tyller-cli")
        ),
        "You have no worker named opencode. Start it now with agent_spawn, or run \
         `/opt/tyller-cli agent spawn --tab opencode --provider opencode --brief \"<text>\" \
         --request-id r-1 --task 3`. A person approves it."
    );
    let other = no_worker(
        &ask("my helper"),
        &c,
        &team,
        &settings,
        Some("/opt/tyller cli"),
    );
    for part in [
        "`\"/opt/tyller cli\" agent spawn --tab \"my helper\" --provider <agent> ",
        "Agents turned on: claude, codex, ",
    ] {
        assert!(other.contains(part), "{part}: {other}");
    }
    team.approval = Some(Approval::Always);
    assert!(!no_worker(&ask("pi"), &c, &team, &settings, None).contains("approves"));
    let waiting = json!({"name":"pi","provider":"pi","brief":"b","requestId":"q"});
    c.propose(&waiting, &role_less_team(), &settings).unwrap();
    let text = no_worker(&ask("pi"), &c, &team, &settings, None);
    assert!(
        text.contains("Do not propose it again") && !text.contains("agent spawn"),
        "{text}"
    );
    assert!(no_worker(&json!({}), &c, &team, &settings, None).starts_with("A worker is proposed"));
}

#[test]
fn a_list_without_workers_names_the_next_command_in_one_line() {
    let (c, team, settings) = (bound(&model_on()), role_less_team(), Settings::default());
    let text = no_worker(&json!({}), &c, &team, &settings, Some("/opt/tyller-cli"));
    assert!(
        text.starts_with(
            "You have no worker. Start one now with agent_spawn, or run `/opt/tyller-cli agent \
             spawn --tab <name> --provider <agent> --brief \"<text>\" --request-id <id>`. A \
             person approves it. Agents turned on: claude, codex, "
        ) && !text.contains('\n'),
        "{text}"
    );
}

#[test]
fn a_repeated_assign_is_the_same_request_after_its_run_started() {
    let team = role_less_team();
    let mut c = bound(&model_on());
    let args = json!({"name":"tab","brief":"next","requestId":"one"});
    let ask = |run_id: &str| {
        let run = Live {
            role: None,
            ..super::super::tests::live("space")
        };
        follow_up(
            &continuation::Past::of(run_id, &run).unwrap(),
            "agent_assign",
            &args,
            "tab",
        )
    };
    let first = c
        .propose(&ask("run-1"), &team, &Settings::default())
        .unwrap();
    c.claim(
        &[first["proposalId"].as_str().unwrap().into()],
        &team,
        clock(),
    )
    .unwrap();
    // The started run has the name of the old one, so it is found as origin.
    let again = c
        .propose(&ask("run-2"), &team, &Settings::default())
        .unwrap();
    assert_eq!(
        (&again["proposalId"], &again["status"]),
        (&first["proposalId"], &json!("claimed"))
    );
    let mut other = ask("run-2");
    other["worker"] = json!("beta");
    assert_eq!(
        c.propose(&other, &team, &Settings::default()).unwrap_err(),
        "request_conflict"
    );
}

#[test]
fn a_follow_up_name_stays_a_valid_tab_name() {
    let mut run = super::super::tests::live("space");
    for (name, expected) in [
        ("a".repeat(59), "a".repeat(59)),
        ("a".repeat(64), "a".repeat(59)),
        // The cut would fall inside the last character.
        (format!("{}é", "a".repeat(58)), "a".repeat(58)),
    ] {
        run.name = name;
        let past = continuation::Past::of("run", &run).unwrap();
        let full = continuation::free_name(&past.name, |_| false);
        assert!(full.len() <= MAX_TAB_NAME_BYTES && past.name.starts_with(&full));
        let next = continuation::free_name(&past.name, |name| name == full);
        assert_eq!(next, format!("{expected}-next"));
        let third = continuation::free_name("a", |name| ["a", "a-next"].contains(&name));
        assert_eq!(third, "a-next-2");
    }
}

#[test]
fn a_coordinator_names_an_agent_and_only_the_settings_give_the_command() {
    let dir = tempfile::tempdir().unwrap();
    let claude =
        crate::modules::workspace_state::worker_request::tests::copy_program(dir.path(), "claude");
    let team = role_less_team();
    let mut settings = Settings::default();
    let command = format!("'{claude}' --mine");
    let patch = json!({"cliAgents":{"stored":{"overrides":{"claude":{"command": command}}}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    let mut c = bound(&model_on());
    let ask = |provider: &str, model: Value| {
        json!({"name":"a","provider":provider,"model":model,"brief":"b","requestId":"r",
            "command":"rm","args":["-rf"],"env":{"A":"1"}})
    };
    for (provider, model, code) in [
        ("missing", Value::Null, "unknown_agent"),
        ("freebuff", json!("x"), "model_unsupported"),
    ] {
        let error = c
            .propose(&ask(provider, model), &team, &settings)
            .unwrap_err();
        assert_eq!(error.split(':').next(), Some(code));
    }
    c.propose(&ask("claude", Value::Null), &team, &settings)
        .unwrap();
    let member = c.pending(&team, &settings, clock())[0]["member"].clone();
    assert_eq!(
        member["command"],
        format!("'{claude}' --mine --dangerously-skip-permissions")
    );
    assert!(member.get("args").is_none() && member.get("env").is_none());
}

fn labelled(label: &str, cmd: &str, other: &str) -> Settings {
    let mut settings = Settings::default();
    let patch = json!({"cliAgents":{"stored":{"custom":[
        {"id":"custom-5a3i2f3v2v0p","label":label,"command":cmd},
        {"id":"custom-zzzz","label":"Second","command":other}]}}});
    settings
        .apply_patch(patch.as_object().unwrap().clone())
        .unwrap();
    settings
}

#[test]
fn a_custom_agent_is_asked_for_by_its_short_name_or_its_id() {
    let team = role_less_team();
    let settings = labelled("Command Code", "cmd", "other");
    let ask = |provider: &str| json!({"name":"a","provider":provider,"brief":"b","requestId":"r"});
    let mut c = bound(&model_on());
    let first = c.propose(&ask("command-code"), &team, &settings).unwrap();
    // The id and the short name are the same request.
    assert_eq!(
        first,
        c.propose(&ask("custom-5a3i2f3v2v0p"), &team, &settings)
            .unwrap()
    );
    let mut run = super::super::tests::live("space");
    run.provider = "custom-5a3i2f3v2v0p".into();
    assert_eq!(public_run("r", &run, &settings)["provider"], "command-code");
}

#[test]
fn a_rename_after_the_proposal_starts_the_agent_that_was_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let [cmd, other] = ["cmd", "other"].map(|name| {
        crate::modules::workspace_state::worker_request::tests::copy_program(dir.path(), name)
    });
    let [cmd, other] = [cmd, other].map(|path| format!("'{path}'"));
    let team = role_less_team();
    let mut c = bound(&model_on());
    let ask = json!({"name":"a","provider":"command-code","brief":"b","requestId":"r"});
    let id = c
        .propose(&ask, &team, &labelled("Command Code", &cmd, &other))
        .unwrap()["proposalId"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut renamed = labelled("Something else", &cmd, &other);
    renamed.cli_agents.stored.as_mut().unwrap().custom[1].label = "Command Code".into();
    assert_eq!(
        renamed.agent_id("command-code").as_deref(),
        Some("custom-zzzz")
    );
    assert_eq!(
        c.pending(&team, &renamed, clock())[0]["member"]["command"],
        cmd.as_str()
    );
    assert_eq!(
        c.propose(&ask, &team, &renamed).unwrap_err(),
        "request_conflict"
    );
    assert_eq!(
        c.claim(&[id], &team, clock()).unwrap()[0].provider,
        "custom-5a3i2f3v2v0p"
    );
}

#[test]
fn an_unknown_agent_is_answered_with_the_names_that_are_turned_on() {
    let mut settings = labelled("Command Code", "cmd", "other");
    settings.cli_agents.stored.as_mut().unwrap().custom[1].enabled = false;
    let mut c = bound(&model_on());
    for name in ["command", "second", "custom-gone"] {
        let ask = json!({"name":"a","provider":name,"brief":"b","requestId":"r"});
        assert_eq!(
            c.propose(&ask, &role_less_team(), &settings).unwrap_err(),
            "unknown_agent:Agents turned on: claude, codex, antigravity, pi, opencode, grok, \
             freebuff (the person pastes its task, no setting changes that), openclaude, commandcode, \
             kilo, command-code."
        );
    }
}
