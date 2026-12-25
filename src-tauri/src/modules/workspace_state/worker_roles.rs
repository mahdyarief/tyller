use std::collections::HashSet;

use crate::modules::agent_adapters::{valid_agent_id, valid_model};
use serde::{Deserialize, Serialize};

const MAX_ROLES: usize = 16;
const MAX_SKILLS: usize = 32;
const MAX_MODELS: usize = 16;
const MAX_CONFIG_BYTES: usize = 64 * 1024;
pub(super) const MAX_PROMPT_BYTES: usize = 16 * 1024;
const MAX_TEXT_BYTES: usize = 16 * 1024;
const MAX_COORDINATOR_INSTRUCTIONS_BYTES: usize = 8192;

/// Worker role configuration scoped to one Space. Pure data, no I/O.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Team {
    pub revision: u32,
    pub instructions: String,
    pub skills: Vec<Skill>,
    pub shared: Vec<String>,
    pub roles: Vec<Role>,
    pub mcp: bool,
    /// Models a proposal or reservation may name. Empty means any.
    #[serde(default)]
    pub models: Vec<AllowedModel>,
    /// Last used coordinator agent and its editable start text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coordinator: Option<CoordinatorSettings>,
    /// Worker approval mode of this Space; absent means ask.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_approval"
    )]
    pub approval: Option<Approval>,
}

/// Two modes per Space, chosen by a person. An unknown stored value means ask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Approval {
    #[default]
    Ask,
    Always,
}

impl Approval {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ask => "ask",
            Self::Always => "always",
        }
    }
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "ask" => Some(Self::Ask),
            "always" => Some(Self::Always),
            _ => None,
        }
    }
}

impl Serialize for Approval {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// Reads the optional field leniently: any unknown or damaged JSON value
/// means ask instead of refusing the whole team file.
fn deserialize_approval<'de, D>(deserializer: D) -> Result<Option<Approval>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct Field;
    impl<'de> serde::de::Visitor<'de> for Field {
        type Value = Option<Approval>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an optional approval mode")
        }
        fn visit_none<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_unit<E>(self) -> Result<Self::Value, E> {
            Ok(None)
        }
        fn visit_some<D: serde::Deserializer<'de>>(
            self,
            deserializer: D,
        ) -> Result<Self::Value, D::Error> {
            Approval::deserialize(deserializer).map(Some)
        }
        fn visit_str<E>(self, value: &str) -> Result<Self::Value, E> {
            Ok(Some(Approval::parse(value).unwrap_or(Approval::Ask)))
        }
        fn visit_string<E>(self, value: String) -> Result<Self::Value, E> {
            Ok(Some(Approval::parse(&value).unwrap_or(Approval::Ask)))
        }
        fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
            Ok(Some(Approval::Ask))
        }
        fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
            Ok(Some(Approval::Ask))
        }
        fn visit_u64<E>(self, _: u64) -> Result<Self::Value, E> {
            Ok(Some(Approval::Ask))
        }
        fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
            Ok(Some(Approval::Ask))
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Self::Value, A::Error> {
            while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
            Ok(Some(Approval::Ask))
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> Result<Self::Value, A::Error> {
            while map
                .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
                .is_some()
            {}
            Ok(Some(Approval::Ask))
        }
    }
    deserializer.deserialize_any(Field)
}

impl<'de> Deserialize<'de> for Approval {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Lenient;
        impl<'de> serde::de::Visitor<'de> for Lenient {
            type Value = Approval;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an approval mode")
            }
            fn visit_str<E>(self, value: &str) -> Result<Approval, E> {
                Ok(Approval::parse(value).unwrap_or(Approval::Ask))
            }
            fn visit_string<E>(self, value: String) -> Result<Approval, E> {
                Ok(Approval::parse(&value).unwrap_or(Approval::Ask))
            }
            fn visit_bool<E>(self, _: bool) -> Result<Approval, E> {
                Ok(Approval::Ask)
            }
            fn visit_i64<E>(self, _: i64) -> Result<Approval, E> {
                Ok(Approval::Ask)
            }
            fn visit_u64<E>(self, _: u64) -> Result<Approval, E> {
                Ok(Approval::Ask)
            }
            fn visit_f64<E>(self, _: f64) -> Result<Approval, E> {
                Ok(Approval::Ask)
            }
            fn visit_unit<E>(self) -> Result<Approval, E> {
                Ok(Approval::Ask)
            }
            fn visit_none<E>(self) -> Result<Approval, E> {
                Ok(Approval::Ask)
            }
            fn visit_some<D: serde::Deserializer<'de>>(
                self,
                deserializer: D,
            ) -> Result<Approval, D::Error> {
                Approval::deserialize(deserializer)
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, _: A) -> Result<Approval, A::Error> {
                Ok(Approval::Ask)
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(self, _: A) -> Result<Approval, A::Error> {
                Ok(Approval::Ask)
            }
        }
        deserializer.deserialize_any(Lenient)
    }
}

impl Team {
    /// The approval mode actually in force; an absent or unknown value means ask.
    pub fn approval_mode(&self) -> Approval {
        self.approval.unwrap_or_default()
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CoordinatorSettings {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AllowedModel {
    pub provider: String,
    pub model: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Skill {
    pub id: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Role {
    pub id: String,
    pub provider: String,
    pub instructions: String,
    pub skills: Vec<String>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn has_bad_control(text: &str) -> bool {
    text.bytes()
        .any(|b| (b < 0x20 && !matches!(b, b'\n' | b'\t' | b'\r')) || b == 0x7f)
}

fn valid_text(text: &str) -> Result<(), String> {
    if text.len() > MAX_TEXT_BYTES {
        return Err("text_too_large".into());
    }
    if has_bad_control(text) {
        return Err("invalid_text".into());
    }
    Ok(())
}

/// Append a skill id unless already present, keeping first-seen order.
fn push_ref<'a>(refs: &mut Vec<&'a str>, id: &'a str) {
    if !refs.contains(&id) {
        refs.push(id);
    }
}

impl Team {
    pub fn validate(&self) -> Result<(), String> {
        if self.roles.len() > MAX_ROLES {
            return Err("too_many_roles".into());
        }
        if self.skills.len() > MAX_SKILLS {
            return Err("too_many_skills".into());
        }
        if self.models.len() > MAX_MODELS {
            return Err("too_many_models".into());
        }
        for entry in &self.models {
            if !valid_agent_id(&entry.provider) {
                return Err("invalid_provider".into());
            }
            if !valid_model(&entry.model) {
                return Err("invalid_model".into());
            }
        }
        if let Some(coordinator) = &self.coordinator {
            if let Some(provider) = &coordinator.provider {
                if !valid_agent_id(provider) {
                    return Err("invalid_provider".into());
                }
            }
            if let Some(model) = &coordinator.model {
                if !valid_model(model) {
                    return Err("invalid_model".into());
                }
            }
            if let (Some(provider), Some(model)) = (&coordinator.provider, &coordinator.model) {
                self.check_model(provider, Some(model))?;
            }
            if let Some(instructions) = &coordinator.instructions {
                if instructions.len() > MAX_COORDINATOR_INSTRUCTIONS_BYTES {
                    return Err("text_too_large".into());
                }
                if has_bad_control(instructions) {
                    return Err("invalid_text".into());
                }
            }
        }
        valid_text(&self.instructions)?;
        let mut ids = HashSet::new();
        for skill in &self.skills {
            if !valid_id(&skill.id) {
                return Err("invalid_skill_id".into());
            }
            if !ids.insert(skill.id.as_str()) {
                return Err("duplicate_id".into());
            }
            valid_text(&skill.text)?;
        }
        for item in &self.shared {
            if !self.has_skill(item) {
                return Err("unknown_skill".into());
            }
        }

        for role in &self.roles {
            if !valid_id(&role.id) {
                return Err("invalid_role_id".into());
            }
            if !ids.insert(role.id.as_str()) {
                return Err("duplicate_id".into());
            }
            if !valid_agent_id(&role.provider) {
                return Err("invalid_provider".into());
            }
            valid_text(&role.instructions)?;
            for reference in &role.skills {
                if !self.has_skill(reference) {
                    return Err("unknown_skill".into());
                }
            }
        }

        let size = serde_json::to_vec(self)
            .map_err(|_| "invalid_config")?
            .len();
        if size > MAX_CONFIG_BYTES {
            return Err("config_too_large".into());
        }
        Ok(())
    }

    /// No model means the CLI default, which is always allowed.
    pub fn check_model(&self, provider: &str, model: Option<&str>) -> Result<(), String> {
        let Some(model) = model else { return Ok(()) };
        if !valid_model(model) {
            return Err("invalid_params".into());
        }
        let listed = |m: &AllowedModel| m.provider == provider && m.model == model;
        if self.models.is_empty() || self.models.iter().any(listed) {
            Ok(())
        } else {
            Err("model_not_allowed".into())
        }
    }

    fn has_skill(&self, id: &str) -> bool {
        self.skills.iter().any(|skill| skill.id == id)
    }

    fn skill(&self, id: &str) -> Option<&Skill> {
        self.skills.iter().find(|skill| skill.id == id)
    }
}

impl Team {
    /// Compose the prompt layers in order: shared, selected role, worker
    /// extra and task skill refs (deduped by first occurrence). The brief is
    /// returned raw when there are no additions.
    pub fn compose(
        &self,
        role: Option<&str>,
        provider: &str,
        extra: &[String],
        task: &[String],
        brief: &str,
    ) -> Result<String, String> {
        self.validate()?;
        if !valid_agent_id(provider) {
            return Err("invalid_provider".into());
        }
        if has_bad_control(brief) {
            return Err("invalid_text".into());
        }

        let selected = match role {
            Some(id) => {
                let found = self
                    .roles
                    .iter()
                    .find(|role| role.id == id)
                    .ok_or("unknown_role")?;
                if found.provider != provider {
                    return Err("provider_mismatch".into());
                }
                Some(found)
            }
            None => None,
        };

        let mut refs: Vec<&str> = Vec::new();
        if let Some(role) = selected {
            for reference in &role.skills {
                push_ref(&mut refs, reference.as_str());
            }
        }
        for reference in extra {
            if !self.has_skill(reference) {
                return Err("unknown_skill".into());
            }
            push_ref(&mut refs, reference.as_str());
        }
        for reference in task {
            if !self.has_skill(reference) {
                return Err("unknown_skill".into());
            }
            push_ref(&mut refs, reference.as_str());
        }

        let mut blocks: Vec<String> = Vec::new();
        if !self.instructions.is_empty() {
            blocks.push(format!(
                "<team-instructions>\n{}\n</team-instructions>",
                self.instructions
            ));
        }
        let mut shared = Vec::new();
        for id in &self.shared {
            push_ref(&mut shared, id);
        }
        for id in &shared {
            let skill = self.skill(id).ok_or("unknown_skill")?;
            blocks.push(format!(
                "<shared id=\"{}\">\n{}\n</shared>",
                skill.id, skill.text
            ));
        }
        if let Some(role) = selected {
            if !role.instructions.is_empty() {
                blocks.push(format!(
                    "<role id=\"{}\">\n{}\n</role>",
                    role.id, role.instructions
                ));
            }
        }
        for id in &refs {
            if shared.contains(id) {
                continue;
            }
            let skill = self.skill(id).ok_or("unknown_skill")?;
            blocks.push(format!(
                "<skill id=\"{}\">\n{}\n</skill>",
                skill.id, skill.text
            ));
        }

        if blocks.is_empty() {
            if brief.len() > MAX_PROMPT_BYTES {
                return Err("prompt_too_large".into());
            }
            return Ok(brief.to_string());
        }
        let mut out = blocks.join("\n\n");
        out.push_str("\n\n");
        out.push_str(brief);
        if out.len() > MAX_PROMPT_BYTES {
            return Err("prompt_too_large".into());
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Team {
        Team {
            revision: 3,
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
            approval: None,
        }
    }

    #[test]
    fn old_and_damaged_approval_values_mean_ask() {
        let mut value = serde_json::to_value(sample()).unwrap();
        value.as_object_mut().unwrap().remove("approval");
        let team: Team = serde_json::from_value(value).unwrap();
        assert_eq!(team.approval, None);
        assert_eq!(team.approval_mode(), Approval::Ask);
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
            let team: Team = serde_json::from_value(value)
                .unwrap_or_else(|e| panic!("{raw}: {e}"));
            assert_eq!(team.approval_mode(), expected, "{raw}");
        }
        let always = Team { approval: Some(Approval::Always), ..sample() };
        assert_eq!(serde_json::to_value(&always).unwrap()["approval"], "always");
        let ask = Team { approval: Some(Approval::Ask), ..sample() };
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
        assert_eq!(team.check_model("codex", Some("-m")), Err("invalid_params".into()));
        team.models = vec![entry("codex", "gpt-5")];
        assert!(team.validate().is_ok());
        assert!(team.check_model("codex", None).is_ok());
        assert!(team.check_model("codex", Some("gpt-5")).is_ok());
        for (provider, model) in [("codex", "gpt-6"), ("claude", "gpt-5")] {
            assert_eq!(team.check_model(provider, Some(model)), Err("model_not_allowed".into()));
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
}
