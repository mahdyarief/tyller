use super::*;

fn sample() -> Team {
    Team {
        revision: 3,
        sub_worker_levels: Some(2),
        plan_first: false,
        instructions: "team base".into(),
        skills: vec![
            Skill {
                id: "common".into(),
                text: "shared rule".into(),
            },
            Skill {
                id: "alpha".into(),
                text: "skill alpha".into(),
            },
            Skill {
                id: "beta".into(),
                text: "skill beta".into(),
            },
            Skill {
                id: "gamma".into(),
                text: "skill gamma".into(),
            },
            Skill {
                id: "delta".into(),
                text: "skill delta".into(),
            },
        ],
        shared: vec!["common".into()],
        roles: vec![Role {
            id: "review".into(),
            provider: "codex".into(),
            instructions: "review code".into(),
            skills: vec!["beta".into(), "alpha".into()],
        }],
        mcp: true,
        models: vec![],
        coordinator: None,
        access: None,
        approval: None,
    }
}

#[test]
fn absent_approval_defaults_to_always_and_damaged_values_mean_ask() {
    let mut value = serde_json::to_value(sample()).unwrap();
    value.as_object_mut().unwrap().remove("approval");
    let team: Team = serde_json::from_value(value).unwrap();
    assert_eq!(team.approval, None);
    assert_eq!(team.approval_mode(), Approval::Always);
    for (raw, expected) in [
        (serde_json::json!("always"), Approval::Always),
        (serde_json::json!("ask"), Approval::Ask),
        (serde_json::json!("sometimes"), Approval::Ask),
        (serde_json::json!(7), Approval::Ask),
        (serde_json::json!(null), Approval::Ask),
        (serde_json::json!(["always"]), Approval::Ask),
        (serde_json::json!({"mode": "always"}), Approval::Ask),
    ] {
        let mut value = serde_json::to_value(sample()).unwrap();
        value["approval"] = raw.clone();
        let team: Team = serde_json::from_value(value).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(team.approval_mode(), expected, "{raw}");
    }
    let always = Team {
        approval: Some(Approval::Always),
        ..sample()
    };
    assert_eq!(serde_json::to_value(&always).unwrap()["approval"], "always");
    let ask = Team {
        approval: Some(Approval::Ask),
        ..sample()
    };
    assert_eq!(serde_json::to_value(&ask).unwrap()["approval"], "ask");
}

#[test]
fn allowed_models_limit_named_models_only() {
    let entry = |provider: &str, model: &str| AllowedModel {
        provider: provider.into(),
        model: model.into(),
    };
    let mut team = sample();
    assert!(team.check_model("codex", Some("anything")).is_ok());
    assert_eq!(
        team.check_model("codex", Some("-m")),
        Err("invalid_params".into())
    );
    team.models = vec![entry("codex", "gpt-5")];
    assert!(team.validate().is_ok());
    assert!(team.check_model("codex", None).is_ok());
    assert!(team.check_model("codex", Some("gpt-5")).is_ok());
    for (provider, model) in [("codex", "gpt-6"), ("claude", "gpt-5")] {
        assert_eq!(
            team.check_model(provider, Some(model)),
            Err("model_not_allowed".into())
        );
    }
    team.models = vec![entry("codex", "--yolo")];
    assert_eq!(team.validate(), Err("invalid_model".into()));
    team.models = vec![entry("codex", "gpt-5"); MAX_MODELS + 1];
    assert_eq!(team.validate(), Err("too_many_models".into()));
}

#[test]
fn settings_saved_before_the_model_list_still_load() {
    let mut value = serde_json::to_value(sample()).unwrap();
    assert!(value.as_object_mut().unwrap().remove("models").is_some());
    assert_eq!(serde_json::from_value::<Team>(value).unwrap(), sample());
}

#[test]
fn shared_refs_resolve_once() {
    let mut team = sample();
    team.shared.push("common".into());
    let out = team
        .compose(None, "claude", &["common".into()], &[], "test")
        .unwrap();
    assert_eq!(out.matches("shared rule").count(), 1);
    team.shared.push("missing".into());
    assert_eq!(team.validate().unwrap_err(), "unknown_skill");
}
#[test]
fn serde_camel_case_roundtrip_and_unknown_field() {
    let team = sample();
    let value = serde_json::to_value(&team).unwrap();
    assert_eq!(value["revision"], 3);
    assert_eq!(value["skills"][0]["id"], "common");
    assert_eq!(value["roles"][0]["provider"], "codex");
    assert_eq!(value["roles"][0]["instructions"], "review code");
    assert_eq!(value["mcp"], true);
    let round: Team = serde_json::from_value(value.clone()).unwrap();
    assert_eq!(round, team);
    let mut bad = value;
    bad["roles"][0]["extra"] = serde_json::json!(true);
    assert!(serde_json::from_value::<Team>(bad).is_err());
}

#[test]
fn default_team_is_valid() {
    assert!(Team::default().validate().is_ok());
}

#[test]
fn validate_limits_ids_providers_refs_and_text() {
    assert!(sample().validate().is_ok());

    let mut team = sample();
    team.roles = (0..=MAX_ROLES)
        .map(|i| Role {
            id: format!("r{i}"),
            provider: "claude".into(),
            instructions: String::new(),
            skills: vec![],
        })
        .collect();
    assert_eq!(team.validate(), Err("too_many_roles".into()));

    let mut team = sample();
    team.skills = (0..=MAX_SKILLS)
        .map(|i| Skill {
            id: format!("s{i}"),
            text: String::new(),
        })
        .collect();
    team.roles.clear();
    assert_eq!(team.validate(), Err("too_many_skills".into()));

    let mut team = sample();
    team.shared = vec!["common".into(); 9000];
    assert_eq!(team.validate(), Err("config_too_large".into()));

    let mut team = sample();
    team.skills.push(Skill {
        id: "alpha".into(),
        text: String::new(),
    });
    assert_eq!(team.validate(), Err("duplicate_id".into()));

    let mut team = sample();
    team.roles.push(Role {
        id: "review".into(),
        provider: "claude".into(),
        instructions: String::new(),
        skills: vec![],
    });
    assert_eq!(team.validate(), Err("duplicate_id".into()));

    let mut team = sample();
    team.skills[0].id = "bad id".into();
    assert_eq!(team.validate(), Err("invalid_skill_id".into()));

    let mut team = sample();
    team.skills[0].id = "café".into();
    assert_eq!(team.validate(), Err("invalid_skill_id".into()));

    let mut team = sample();
    team.roles[0].provider = "claude --yolo".into();
    assert_eq!(team.validate(), Err("invalid_provider".into()));

    let mut team = sample();
    team.roles[0].skills = vec!["missing".into()];
    assert_eq!(team.validate(), Err("unknown_skill".into()));

    let mut team = sample();
    team.instructions = "a\u{0}b".into();
    assert_eq!(team.validate(), Err("invalid_text".into()));

    let mut team = sample();
    team.skills[0].text = "x".repeat(MAX_TEXT_BYTES + 1);
    assert_eq!(team.validate(), Err("text_too_large".into()));
}

#[test]
fn compose_preserves_raw_brief_without_additions() {
    let team = Team::default();
    let brief = "raw brief\nwith\ttabs";
    assert_eq!(
        team.compose(None, "claude", &[], &[], brief).unwrap(),
        brief
    );
    let team = Team {
        roles: vec![Role {
            id: "empty".into(),
            provider: "claude".into(),
            instructions: String::new(),
            skills: vec![],
        }],
        ..Team::default()
    };
    assert_eq!(
        team.compose(Some("empty"), "claude", &[], &[], brief)
            .unwrap(),
        brief
    );
}

#[test]
fn compose_layers_and_dedups_skill_refs_in_order() {
    let team = sample();
    let extra = vec!["gamma".to_string(), "beta".to_string()];
    let task = vec!["delta".to_string(), "alpha".to_string()];
    let out = team
        .compose(Some("review"), "codex", &extra, &task, "Do work")
        .unwrap();

    let order = [
        "<skill id=\"beta\">",
        "<skill id=\"alpha\">",
        "<skill id=\"gamma\">",
        "<skill id=\"delta\">",
    ];
    let positions: Vec<usize> = order.iter().map(|tag| out.find(tag).expect(tag)).collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert_eq!(out.matches("<skill id=\"beta\">").count(), 1);
    assert_eq!(out.matches("<skill id=\"alpha\">").count(), 1);

    let team_ix = out.find("<team-instructions>").unwrap();
    let shared_ix = out.find("<shared id=").unwrap();
    let role_ix = out.find("<role id=\"review\">").unwrap();
    let skill_ix = out.find("<skill id=\"beta\">").unwrap();
    assert!(team_ix < shared_ix && shared_ix < role_ix && role_ix < skill_ix);
    assert!(out.ends_with("\n\nDo work"));
    assert!(out.contains("shared rule"));
    assert!(out.contains("review code"));
}

#[test]
fn compose_checks_role_provider_and_refs() {
    let team = sample();
    assert_eq!(
        team.compose(Some("missing"), "codex", &[], &[], "x"),
        Err("unknown_role".into())
    );
    assert_eq!(
        team.compose(Some("review"), "claude", &[], &[], "x"),
        Err("provider_mismatch".into())
    );
    assert_eq!(
        team.compose(None, "/bin/sh", &[], &[], "x"),
        Err("invalid_provider".into())
    );
    assert_eq!(
        team.compose(None, "claude", &["missing".into()], &[], "x"),
        Err("unknown_skill".into())
    );
    assert_eq!(
        team.compose(None, "claude", &[], &["missing".into()], "x"),
        Err("unknown_skill".into())
    );
    assert_eq!(
        team.compose(None, "claude", &[], &[], "bad\u{7f}"),
        Err("invalid_text".into())
    );
}

#[test]
fn compose_enforces_prompt_size_limit() {
    let team = Team::default();
    let brief = "x".repeat(MAX_PROMPT_BYTES);
    assert!(team.compose(None, "claude", &[], &[], &brief).is_ok());
    let too_long = "x".repeat(MAX_PROMPT_BYTES + 1);
    assert_eq!(
        team.compose(None, "claude", &[], &[], &too_long),
        Err("prompt_too_large".into())
    );
    let team = sample();
    let near = "x".repeat(MAX_PROMPT_BYTES - 1);
    assert_eq!(
        team.compose(Some("review"), "codex", &[], &[], &near),
        Err("prompt_too_large".into())
    );
}
