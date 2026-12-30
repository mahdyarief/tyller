use super::super::worker_roles::Team;
use super::*;
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
pub(super) fn full(c: &Context) -> bool {
    use super::super::team_store;
    team_store::path(&c.workspace, &c.space.id, &c.space.root)
        .and_then(|path| team_store::load(&path))
        .is_ok_and(|t| t.full_access())
}

pub(in super::super) fn save_settings(
    app: &AppHandle,
    caller: &Caller,
    space: &str,
    path: &std::path::Path,
    team: Team,
) -> Result<Team, String> {
    if let Caller::Browser(device) = caller {
        if (team.full_access() || super::super::team_store::load(path)?.full_access())
            && !app.state::<WebRemoteState>().devices().terminal_input(
                &device.device_id,
                device.grant_epoch,
                space,
            )
        {
            return Err("terminal_input_required".into());
        }
    }
    super::super::team_store::save_settings(path, team)
}

pub(super) fn terminal(app: &AppHandle, c: &Context) -> bool {
    match &c.caller {
        Caller::Desktop(_) => true,
        Caller::Browser(s) => app.state::<WebRemoteState>().devices().terminal_input(
            &s.device_id,
            s.grant_epoch,
            &c.space.id,
        ),
    }
}

pub(super) fn check(app: &AppHandle, c: &Context, action: &ChatAction) -> Result<(), String> {
    use super::super::team_store;
    if matches!(
        action,
        ChatAction::Snapshot {}
            | ChatAction::LocateTurn { .. }
            | ChatAction::LocateMessage { .. }
            | ChatAction::TaskActivity { .. }
            | ChatAction::Updates { .. }
            | ChatAction::ReadImage { .. }
            | ChatAction::Page { .. }
            | ChatAction::Search { .. }
            | ChatAction::MemoryRead { .. }
            | ChatAction::Stop { .. }
    ) || terminal(app, c)
    {
        return Ok(());
    }
    if team_store::load(&team_store::path(&c.workspace, &c.space.id, &c.space.root)?)?.full_access()
    {
        return Err("terminal_input_required".into());
    }
    Ok(())
}

impl serde::Serialize for super::Owner {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Terminal(pty) => ("terminal", pty).serialize(serializer),
            Self::Bot(space, activation) => {
                ("bot", &space.id, &space.root, activation).serialize(serializer)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::modules::workspace_state::worker_roles::{Approval, Team};
    #[test]
    fn existing_spaces_inherit_defaults_and_keep_explicit_choices() {
        let mut stored = serde_json::to_value(Team::default()).unwrap();
        let team: Team = serde_json::from_value(stored.clone()).unwrap();
        assert!(team.full_access());
        assert_eq!(team.approval_mode(), Approval::Always);
        stored["access"] = "limited".into();
        stored["approval"] = "ask".into();
        let team: Team = serde_json::from_value(stored).unwrap();
        assert!(!team.full_access());
        assert_eq!(team.approval_mode(), Approval::Ask);
    }
}
