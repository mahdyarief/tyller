use super::*;

/// Proposal state survives engine changes. The terminal binding, if any,
/// stays on Coordinator and cannot be manufactured by a bridge.
pub(in super::super) struct Board {
    pub(in super::super) owner: Owner,
    pub(super) epoch: u32,
    pub(in super::super) proposals: HashMap<String, Proposal>,
    pub(super) declined: HashMap<String, String>,
    pub(in super::super) allow: Option<allow::Allowance>,
    pub(in super::super) events: super::super::super::coordinator_bot::events::Inbox,
    #[cfg(any(unix, test))]
    receipts: HashMap<String, (String, Value)>,
    pub(super) claims: HashMap<String, (u64, Option<String>)>,
    /// Tasks whose closing summary was asked for once.
    pub(super) late: HashSet<u32>,
}

impl std::ops::Deref for Coordinator {
    type Target = Board;
    fn deref(&self) -> &Board {
        &self.board
    }
}
impl std::ops::DerefMut for Coordinator {
    fn deref_mut(&mut self) -> &mut Board {
        &mut self.board
    }
}

impl Board {
    pub(in super::super) fn terminal(pty: u32, epoch: u32) -> Self {
        Self::new(Owner::Terminal(pty), epoch)
    }
    pub(in super::super) fn new(owner: Owner, epoch: u32) -> Self {
        Self {
            owner,
            epoch,
            events: Default::default(),
            proposals: Default::default(),
            declined: Default::default(),
            allow: None,
            #[cfg(any(unix, test))]
            receipts: Default::default(),
            claims: Default::default(),
            late: Default::default(),
        }
    }
    pub(in super::super) fn current(&self, space: &str, root: &str, epoch: u64) -> bool {
        matches!(&self.owner,Owner::Bot(key,a) if key.id==space && key.root==root && *a==epoch)
    }
    #[cfg(any(unix, test))]
    pub(in super::super) fn refresh_receipt(&self, result: &Value) -> Value {
        if let Some(id) = result["proposalId"].as_str() {
            let status = if self
                .declined
                .get(id)
                .is_some_and(|s| s.starts_with('\u{1}'))
            {
                "claimed"
            } else if self.declined.contains_key(id) {
                "declined"
            } else if let Some(p) = self.proposals.get(id).filter(|p| p.until > clock()) {
                if p.member.is_some() {
                    return result.clone();
                } else {
                    "claimed"
                }
            } else {
                "expired"
            };
            return json!({"proposalId":id,"status":status});
        }
        result.clone()
    }
    #[cfg(any(unix, test))]
    pub(in super::super) fn once(
        &mut self,
        op: &str,
        args: &Value,
        apply: impl FnOnce(&mut Self) -> Result<Value, String>,
    ) -> Result<Value, String> {
        let digest = fingerprint(args)?;
        let key = if op == "task_update" {
            digest.clone()
        } else {
            fingerprint((op, args["requestId"].as_str().ok_or("invalid_params")?))?
        };
        if let Some((known, result)) = self.receipts.get(&key) {
            if *known != digest {
                return Err("request_conflict".into());
            }
            return Ok(self.refresh_receipt(result));
        }
        // Never evict a successful request to make room for a duplicate.
        if self.receipts.len() >= 8192 {
            return Err("rate_limited".into());
        }
        let result = apply(self)?;
        if result.get("proposalId").is_some() || op.starts_with("task_") || op == "ask_owner" {
            self.receipts.insert(key, (digest, result.clone()));
        }
        Ok(result)
    }
    /// A start that did not happen answers no later request.
    pub(in super::super) fn forget_start(&mut self, proposal: &str) {
        self.proposals.remove(proposal);
        #[cfg(any(unix, test))]
        self.receipts
            .retain(|_, (_, result)| result["proposalId"] != proposal);
    }
    // Only a pending human review can opt into a shared folder. Automatic
    // admission has already run. Bind the exact placement shown to the user.
    pub(in super::super) fn prepare_shared_review(
        &mut self,
        registry: &workspace::WorkspaceRegistry,
        root: &str,
    ) {
        use crate::modules::git::task_worktree::placement::{has_repository, Batch};
        let mut pending = self
            .proposals
            .values_mut()
            .filter(|p| p.preview.get().is_none())
            .filter_map(|p| p.member.as_mut())
            .filter(|m| m.placement.is_none() && m.target.is_none())
            .peekable();
        if pending.peek().is_none() || has_repository(Path::new(root)).unwrap_or(true) {
            return;
        }
        let Some(home) = dirs::home_dir() else { return };
        if matches!(Batch::review(registry, root, &home), Ok(None)) {
            for member in pending {
                member.placement = Some("shared".into());
            }
        }
    }

    pub(in super::super) fn bind(
        &mut self,
        session: &str,
        members: &[Member],
        now: u64,
    ) -> Result<(), String> {
        self.claims.retain(|_, (until, _)| *until > now);
        self.claims.insert(
            fingerprint((session, members))?,
            (now + REVIEW_TTL_MS, None),
        );
        Ok(())
    }
    pub(in super::super) fn review_owner(
        &mut self,
        session: &str,
        members: &[Member],
        request: &str,
        now: u64,
    ) -> Result<Option<Owner>, String> {
        let Some((until, bound)) = self.claims.get_mut(&fingerprint((session, members))?) else {
            return Ok(None);
        };
        if *until <= now || bound.get_or_insert_with(|| request.into()) != request {
            return Err("stale_context".into());
        }
        Ok(Some(self.owner.clone()))
    }
}
impl Workers {
    pub(in super::super) fn claimed_started(
        &mut self,
        space: &str,
        coordinator: Option<Owner>,
        member: &Member,
    ) {
        if let Some(c) = match coordinator {
            Some(Owner::Bot(..)) => self.bots.get_mut(space),
            _ => self.coordinators.get_mut(space).map(|c| &mut c.board),
        } {
            c.claimed_started(member);
        }
    }

    pub(in super::super) fn start_board(&mut self, start: &PendingStart) -> Option<&mut Board> {
        match &start.owner {
            Owner::Bot(..) => self.bots.get_mut(&start.space_id),
            Owner::Terminal(_) => self
                .coordinators
                .get_mut(&start.space_id)
                .filter(|c| c.live)
                .map(|c| &mut c.board),
        }
        .filter(|b| b.owner == start.owner)
    }
    #[allow(clippy::too_many_arguments)]
    pub(in super::super) fn review_owner(
        &mut self,
        space: &str,
        root: &str,
        epoch: u64,
        session: &str,
        members: &[Member],
        request: &str,
        team: &Team,
        auto: Option<&PendingStart>,
        terminal: Option<Owner>,
    ) -> Result<Option<Owner>, String> {
        if let Some(start) = auto {
            let board = self.start_board(start).filter(|b| {
                b.current(space, root, epoch) && team.mcp || Some(&b.owner) == terminal.as_ref()
            });
            auto_guard(start, team, board.as_deref())?;
            return Ok(Some(start.owner.clone()));
        }
        if let Some(board) = self
            .bots
            .get_mut(space)
            .filter(|b| team.mcp && b.current(space, root, epoch))
        {
            if let Some(owner) = board.review_owner(session, members, request, clock())? {
                return Ok(Some(owner));
            }
        }
        let chat = self.chat_owner((space, root, epoch), team.mcp, members);
        Ok(chat.or(terminal))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::super::coordinator_bot::SpaceKey;
    use super::*;
    fn bot() -> Board {
        Board::new(
            Owner::Bot(
                SpaceKey {
                    id: "s".into(),
                    root: "/project".into(),
                },
                5,
            ),
            5,
        )
    }
    #[test]
    fn two_providers_one_bot_and_exact_nontransferable_claim() {
        let mut b = bot();
        let team = super::super::tests::role_less_team();
        let mut lists = tasks::TaskLists::default();
        let mut ids = vec![];
        for provider in ["claude", "codex"] {
            let args = json!({"requestId":provider,"provider":provider,"name":provider,"brief":"synthetic"});
            for _ in 0..2 {
                let result = b
                    .once("agent_spawn", &args, |b| {
                        let (id, _) = resolve_proposal_task(
                            &mut lists,
                            b,
                            "s",
                            "agent_spawn",
                            &args,
                            None,
                            clock(),
                        )?
                        .unwrap();
                        let mut request = args.clone();
                        request["task"] = json!(id);
                        b.propose(&request, &team, &Settings::default())
                    })
                    .unwrap();
                let id = result["proposalId"].as_str().unwrap().to_owned();
                if !ids.contains(&id) {
                    ids.push(id)
                }
            }
        }
        assert_eq!(lists.tasks("s").len(), 2);
        assert_eq!(ids.len(), 2);
        let members = b.claim(&ids, &team, clock()).unwrap();
        assert!(b.claim(&ids, &team, clock()).is_err());
        assert_ne!(members[0].provider, members[1].provider);
        assert_ne!(members[0].task, members[1].task);
        b.bind("viewer", &members, 1).unwrap();
        let mut altered = members.clone();
        altered[0].brief.push('!');
        assert_eq!(b.review_owner("viewer", &altered, "a", 2).unwrap(), None);
        assert_eq!(b.review_owner("other", &members, "a", 2).unwrap(), None);
        assert_eq!(
            b.review_owner("viewer", &members, "a", 2).unwrap(),
            Some(b.owner.clone())
        );
        assert!(b.review_owner("viewer", &members, "b", 2).is_err());
        assert!(b
            .review_owner("viewer", &members, "a", 2 + REVIEW_TTL_MS)
            .is_err());
        assert!(!b.current("s", "/else", 5));
        assert!(!b.current("s", "/project", 6));
    }
    #[test]
    fn two_bot_workers_use_the_reviewed_non_git_folder_without_losing_ownership() {
        let (_tmp, root) = crate::modules::git::testutil::scratch();
        let registry = workspace::WorkspaceRegistry::default();
        let path = crate::modules::fs::to_canon(&root);
        let team = super::super::tests::role_less_team();
        let mut b = bot();
        let mut ids = vec![];
        for (n, name) in ["oak", "elm", "explicit"].iter().enumerate() {
            let mut args =
                json!({"requestId":name,"provider":"kilo","name":name,"brief":"test","task":n+1});
            if n == 2 {
                args["placement"] = json!("worktree");
            }
            let res = b.propose(&args, &team, &Settings::default()).unwrap();
            ids.push(res["proposalId"].as_str().unwrap().to_owned());
        }
        b.prepare_shared_review(&registry, &path);
        assert!(b.proposals[&ids[0]]
            .member
            .as_ref()
            .unwrap()
            .placement
            .is_none());
        registry.authorize(&root).unwrap();
        b.prepare_shared_review(&registry, &path);
        assert_eq!(
            b.proposals[&ids[2]]
                .member
                .as_ref()
                .unwrap()
                .placement
                .as_deref(),
            Some("worktree")
        );
        let members = b.claim(&ids[..2], &team, clock()).unwrap();
        assert!(members
            .iter()
            .all(|m| m.placement.as_deref() == Some("shared")));
        let plans = placement::review(
            Some(&registry),
            &path,
            "s",
            "viewer",
            &members,
            &tasks::TaskLists::default(),
        )
        .unwrap();
        assert_eq!(plans.len(), 2);
        assert!(plans
            .iter()
            .all(|p| p.path() == path && !p.clean_worktree()));
        b.bind("viewer", &members, 1).unwrap();
        assert_eq!(
            b.review_owner("viewer", &members, "a", 2).unwrap(),
            Some(b.owner.clone())
        );
        assert!(members.iter().all(|m| b.claimed_started(m)));
        assert!(!root.join(".git").exists());
    }

    #[test]
    fn retry_never_repeats_task_creation_or_revision_change() {
        let mut b = bot();
        let mut lists = tasks::TaskLists::default();
        let args = json!({"requestId":"job","title":"Test"});
        let create = b
            .once("task_create", &args, |_| {
                let t = lists.agent_create("s", None, 5, "job", "Test", "", "", 1)?;
                Ok(json!({"task":t.id,"revision":t.revision}))
            })
            .unwrap();
        assert_eq!(create, b.once("task_create", &args, |_| panic!()).unwrap());
        assert!(b
            .once(
                "task_create",
                &json!({"requestId":"job","title":"Other"}),
                |_| panic!()
            )
            .is_err());
        assert_eq!(lists.tasks("s").len(), 1);
        let task = lists.tasks("s")[0].clone();
        let args = json!({"task":task.id,"revision":task.revision,"title":"Next"});
        let update = |lists: &mut tasks::TaskLists| {
            let worker = lists.worker("s", task.id, &HashMap::new());
            lists
                .agent_update_detail(
                    "s",
                    None,
                    task.id,
                    task.revision,
                    super::super::super::super::task_list::Change {
                        title: Some("Next".into()),
                        ..Default::default()
                    },
                    worker,
                    2,
                )
                .map(|t| json!(t.revision))
                .map_err(task_update_error)
        };
        let revision = b
            .once("task_update", &args, |_| update(&mut lists))
            .unwrap();
        assert_eq!(
            revision,
            b.once("task_update", &args, |_| panic!()).unwrap()
        );
        assert!(update(&mut lists).is_err());
    }
}
