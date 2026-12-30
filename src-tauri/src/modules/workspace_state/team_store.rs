use super::worker_request::{fingerprint, Member};
use super::worker_roles::Team;
use std::path::{Path, PathBuf};

pub(super) fn path(workspace: &Path, space: &str, root: &str) -> Result<PathBuf, String> {
    let key = fingerprint((space, root))?;
    Ok(workspace.with_file_name(format!("workers-{key}.json")))
}

pub(super) fn tasks_path(workspace: &Path, space: &str, root: &str) -> Result<PathBuf, String> {
    let key = fingerprint((space, root))?;
    Ok(workspace.with_file_name(format!("tasks-{key}.json")))
}

/// It exists while the owner approves plans first.
pub(super) fn plan_first_path(path: &Path) -> PathBuf {
    path.with_extension("plan-first")
}

/// A Space whose settings were never saved: everything is allowed, so the
/// coordinator has its task and worker tools as soon as a person turns agent
/// orchestration on. A saved "off" always wins.
fn unsaved() -> Team {
    Team {
        mcp: true,
        ..Team::default()
    }
}

pub(super) fn load(path: &Path) -> Result<Team, String> {
    let mut team = read(path)?;
    team.plan_first = plan_first_path(path)
        .try_exists()
        .map_err(|_| "Cannot read team settings")?;
    Ok(team)
}

fn read(path: &Path) -> Result<Team, String> {
    use std::io::Read;
    let file = match std::fs::File::open(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(unsaved()),
        Err(_) => return Err("Cannot open team settings".into()),
        Ok(file) => file,
    };
    let mut bytes = Vec::new();
    file.take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| "Cannot read team settings")?;
    if bytes.len() > 65536 {
        return Err("Team settings are too large".into());
    }
    let team: Team = serde_json::from_slice(&bytes).map_err(|_| "Invalid team settings")?;
    team.validate()?;
    Ok(team)
}

pub(super) fn save(path: &Path, mut team: Team) -> Result<Team, String> {
    if team.revision != load(path)?.revision {
        return Err("Settings changed. Reopen settings before saving.".into());
    }
    team.revision = team.revision.checked_add(1).ok_or("revision overflow")?;
    team.validate()?;
    let bytes = serde_json::to_vec(&team).map_err(|_| "Invalid team")?;
    if bytes.len() > 65536 {
        return Err("Team settings are too large".into());
    }
    crate::modules::fs::file::write_atomic(path, &bytes)
        .map_err(|_| "Cannot save team settings")?;
    Ok(team)
}

/// saveSettings neither changes nor drops the approval mode.
pub(super) fn save_settings(path: &Path, mut incoming: Team) -> Result<Team, String> {
    let existing = load(path)?;
    incoming.approval = existing.approval;
    incoming.sub_worker_levels = existing.sub_worker_levels;
    incoming.plan_first = existing.plan_first;
    save(path, incoming)
}

/// Writes only the approval mode, beside the other team fields, without
/// changing the team revision or any proposal in flight.
pub(super) fn set_approval(
    path: &Path,
    approval: super::worker_roles::Approval,
) -> Result<Team, String> {
    set(path, |team| team.approval = Some(approval))
}

/// Only the owner's panel comes here, so no worker can raise its own limit.
pub(super) fn set_sub_levels(path: &Path, levels: u32) -> Result<Team, String> {
    if levels > super::worker_roles::MAX_SUB_LEVELS {
        return Err("invalid_params".into());
    }
    set(path, |team| team.sub_worker_levels = Some(levels))
}

pub(super) fn set_plan_first(path: &Path, on: bool) -> Result<Team, String> {
    let file = plan_first_path(path);
    let done = if on {
        crate::modules::fs::file::write_atomic(&file, b"on")
    } else {
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    };
    done.map_err(|_| "Cannot save team settings")?;
    load(path)
}

fn set(path: &Path, change: impl FnOnce(&mut Team)) -> Result<Team, String> {
    let mut team = load(path)?;
    change(&mut team);
    let bytes = serde_json::to_vec(&team).map_err(|_| "Invalid team")?;
    if bytes.len() > 65536 {
        return Err("Team settings are too large".into());
    }
    crate::modules::fs::file::write_atomic(path, &bytes)
        .map_err(|_| "Cannot save team settings")?;
    Ok(team)
}

pub(super) fn compose(team: &Team, members: &[Member]) -> Result<Vec<Member>, String> {
    if members.len() > crate::modules::agent_tasks::MAX_BATCH_MEMBERS {
        return Err("Too many workers".into());
    }
    members
        .iter()
        .map(|m| {
            if m.brief.trim().is_empty() {
                return Err("Missing task".into());
            }
            team.check_model(&m.provider, m.model.as_deref())?;
            let mut member = m.clone();
            member.title = Some(super::worker_request::resolve_title(
                m.title.as_deref(),
                &m.brief,
            )?);
            member.brief = team.compose(
                m.role.as_deref(),
                &m.provider,
                &m.skills,
                &m.task_skills,
                &m.brief,
            )?;
            Ok(member)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn coordinator_metadata_stays_with_the_space() {
        use super::super::worker_roles::CoordinatorSettings;
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let team = path(&workspace, "space", "/a").unwrap();
        let coordinator = Some(CoordinatorSettings {
            provider: Some("codex".into()),
            model: Some("test-model".into()),
            instructions: Some("Answer briefly".into()),
        });
        save_settings(
            &team,
            Team {
                coordinator: coordinator.clone(),
                ..Team::default()
            },
        )
        .unwrap();
        assert_eq!(load(&team).unwrap().coordinator, coordinator);
        assert!(load(&path(&workspace, "space", "/b").unwrap())
            .unwrap()
            .coordinator
            .is_none());
    }

    #[test]
    fn approval_is_kept_across_save_settings_and_written_without_a_revision_bump() {
        use super::super::worker_roles::Approval;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let saved = save(
            &path,
            Team {
                mcp: true,
                ..Team::default()
            },
        )
        .unwrap();
        assert_eq!(saved.revision, 1);
        let set = set_approval(&path, Approval::Always).unwrap();
        assert_eq!(set.revision, 1, "setApproval does not invalidate proposals");
        assert_eq!(load(&path).unwrap().approval, Some(Approval::Always));
        // saveSettings keeps it even when the client omits or flips it.
        for incoming_approval in [None, Some(Approval::Ask)] {
            let mut incoming = load(&path).unwrap();
            incoming.approval = incoming_approval;
            incoming.instructions = "changed".into();
            let saved = save_settings(&path, incoming).unwrap();
            assert_eq!(saved.approval, Some(Approval::Always));
            assert_eq!(load(&path).unwrap().approval, Some(Approval::Always));
        }
        assert_eq!(load(&path).unwrap().revision, 3);
    }

    #[test]
    fn plan_approval_is_off_until_the_owner_turns_it_on_and_survives_other_saves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        assert!(!load(&path).unwrap().plan_first);
        assert!(set_plan_first(&path, true).unwrap().plan_first);
        save_settings(&path, unsaved()).unwrap();
        assert!(load(&path).unwrap().plan_first);
        // Build 0e0ce187 refuses settings with a field that it does not know.
        let stored = std::fs::read_to_string(&path).unwrap();
        assert!(!stored.contains("planFirst"));
        assert!(!set_plan_first(&path, false).unwrap().plan_first);
        assert!(!set_plan_first(&path, false).unwrap().plan_first);
    }

    #[test]
    fn set_approval_refuses_a_file_over_the_size_limit_and_leaves_it_readable() {
        use super::super::worker_roles::{Approval, Skill};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let mut team = Team {
            mcp: true,
            skills: (0..4)
                .map(|i| Skill {
                    id: format!("s{i}"),
                    text: String::new(),
                })
                .collect(),
            ..Team::default()
        };
        let base = serde_json::to_vec(&team).unwrap().len();
        let mut remaining = 65536usize.saturating_sub(base);
        for skill in &mut team.skills {
            let take = remaining.min(16384);
            skill.text = "x".repeat(take);
            remaining -= take;
        }
        assert_eq!(remaining, 0);
        let bytes = serde_json::to_vec(&team).unwrap();
        assert_eq!(bytes.len(), 65536);
        std::fs::write(&path, &bytes).unwrap();
        assert!(load(&path).is_ok(), "the old file stays readable");
        let error = set_approval(&path, Approval::Always).unwrap_err();
        assert_eq!(error, "Team settings are too large");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "the old file is left");
        assert!(load(&path).is_ok());
    }

    /// Written by a version that still had roles, skills and shared texts.
    #[test]
    fn a_file_with_roles_and_skills_loads_and_survives_every_kind_of_save() {
        use super::super::worker_roles::Approval;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("team.json");
        let old = serde_json::json!({
            "revision": 4,
            "instructions": "team text",
            "skills": [{"id": "lint", "text": "run lint"}],
            "shared": ["lint"],
            "roles": [{"id": "review", "provider": "codex", "instructions": "review code", "skills": ["lint"]}],
            "mcp": false,
            "models": [{"provider": "codex", "model": "gpt-5"}],
            "coordinator": {"provider": "claude", "instructions": "start text"},
        });
        std::fs::write(&path, old.to_string()).unwrap();
        let mut team = load(&path).unwrap();
        assert_eq!(serde_json::to_value(&team).unwrap(), old);

        team.mcp = true;
        team.coordinator.as_mut().unwrap().model = Some("opus".into());
        // The coordinator's model must be on the list too.
        assert_eq!(save(&path, team.clone()).unwrap_err(), "model_not_allowed");
        team.coordinator.as_mut().unwrap().provider = Some("codex".into());
        team.coordinator.as_mut().unwrap().model = Some("gpt-5".into());
        save_settings(&path, team).unwrap();
        set_approval(&path, Approval::Always).unwrap();

        let mut expected = old;
        expected["revision"] = 5.into();
        expected["mcp"] = true.into();
        expected["coordinator"]["provider"] = "codex".into();
        expected["coordinator"]["model"] = "gpt-5".into();
        expected["approval"] = "always".into();
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(stored, expected);
    }

    #[test]
    fn revision_and_space_boundary() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = dir.path().join("workspace.json");
        let a = path(&workspace, "a", "/same").unwrap();
        let b = path(&workspace, "b", "/same").unwrap();
        let team = load(&a).unwrap();
        assert!(team.mcp, "on until somebody saves otherwise");
        assert_eq!(save(&a, team.clone()).unwrap().revision, 1);
        assert!(save(&a, team).is_err());
        assert_eq!(load(&b).unwrap().revision, 0);
        let off = Team {
            mcp: false,
            ..load(&b).unwrap()
        };
        save(&b, off).unwrap();
        assert!(!load(&b).unwrap().mcp, "a saved off stays off");
        set_approval(&b, super::super::worker_roles::Approval::Always).unwrap();
        assert!(!load(&b).unwrap().mcp);
        assert_ne!(a, path(&workspace, "a", "/other").unwrap());
    }
}
