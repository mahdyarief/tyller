//! Read the reserved run and placement before entering the admission loop.
use super::super::*;
use super::{Combined, Frame};
use crate::modules::workspace_state::{task_list::flow::Phase, team_store, usage};

#[derive(PartialEq)]
pub(in super::super) struct Start {
    frame: Frame,
    checkout: placement::Summary,
    run: String,
    phase: Phase,
}

pub(in super::super) type Prepared = Result<Option<(Start, Combined)>, String>;

pub(in super::super) fn prepare_start(
    app: &AppHandle,
    caller: &Caller,
    req: &Request,
    auto: Option<&delegation::PendingStart>,
    i: usize,
) -> Prepared {
    let Action::Approve {
        approval_id,
        members,
        ..
    } = &req.action
    else {
        return Ok(None);
    };
    let start = app.state::<WorkspaceService>().with_session(|s| {
        if s.stamp.boot_id.as_str() != req.boot_id {
            return Err("stale_context".into());
        }
        let (meta, root) = usage::local_root(&s.model, &req.space_id)?;
        let (_, permissions) = caller.context_for(app, meta, &req.action)?;
        if !permissions.allows(Permission::Assign) || !permissions.allows(Permission::Approve) {
            return Err("permission denied".into());
        }
        check_enabled(meta, req.activation_epoch)?;
        if let Some(start) = auto {
            may_begin(app, s, start, meta)?;
        }
        let team = team_store::load(&team_store::path(&s.path, &req.space_id, &root)?)?;
        let state = app.state::<Mutex<Workers>>();
        let host = state.lock().map_err(|_| "unavailable")?;
        let Some(ticket) = host
            .tickets
            .get(approval_id)
            .filter(|t| t.space == meta.id && t.state != TicketState::Committed)
        else {
            return Ok(None);
        };
        Start::read(
            &host.tasklists,
            meta,
            &team,
            ticket,
            i,
            members.get(i).ok_or("stale_context")?,
        )
    })?;
    let Some(start) = start else { return Ok(None) };
    start.probe(&app.state::<workspace::WorkspaceRegistry>())
}

impl Start {
    pub fn new(frame: Frame, checkout: placement::Summary, run: String, phase: Phase) -> Self {
        Self {
            frame,
            checkout,
            run,
            phase,
        }
    }
    pub fn probe(self, registry: &workspace::WorkspaceRegistry) -> Prepared {
        let phase = match self.phase {
            Phase::Review => super::Phase::Review(&self.run),
            Phase::Test => super::Phase::Test(&self.run),
            _ => return Err("stale_context".into()),
        };
        let next = self.frame.start(registry, &self.checkout, phase)?;
        Ok(Some((self, next)))
    }

    pub fn read(
        lists: &tasks::TaskLists,
        meta: &SpaceMeta,
        team: &Team,
        ticket: &Ticket,
        i: usize,
        member: &Member,
    ) -> Result<Option<Self>, String> {
        if ticket.state == TicketState::Committed {
            return Ok(None);
        }
        let Some(id) = member.task else {
            return Ok(None);
        };
        let epoch = meta
            .orchestration
            .unwrap_or_default()
            .activation_epoch
            .into();
        let root = meta.root.as_deref().ok_or("no_context")?;
        let Some(frame) = Frame::get(lists, &meta.id, root, epoch, team, id) else {
            return Ok(None);
        };
        let phase = frame.flow.phase_of(&member.tab_name, member.phase);
        if !matches!(phase, Phase::Review | Phase::Test) {
            return Ok(None);
        }
        if frame.scope.task != id {
            return Err(super::lifecycle::failure(super::Retry::Scope));
        }
        let checkout = ticket
            .placements
            .get(i)
            .ok_or("stale_context")?
            .summary("bound");
        let run = ticket
            .batch
            .members
            .get(i)
            .ok_or("stale_context")?
            .run_id
            .clone();
        Ok(Some(Self::new(frame, checkout, run, phase)))
    }

    pub fn confirm(self_or_none: Option<Self>, prepared: Prepared) -> Prepared {
        let ready = prepared?;
        if ready.as_ref().map(|(start, _)| start) != self_or_none.as_ref() {
            return Err("stale_context".into());
        }
        Ok(ready)
    }

    pub fn save(self, lists: &mut tasks::TaskLists, data: Combined) {
        self.frame.save(lists, data);
    }
}
