use super::super::super::worker_host::next_move::{self, Open};
use super::*;

impl Host for AppHandle {
    fn answer(&self, c: &Context, ask: &TaskAnswer, prepare: Prepare) -> Result<(), String> {
        super::super::super::worker_host::answer_task(self, c, ask, prepare)
    }
    fn comment(&self, c: &Context, ask: &TaskComment, prepare: Prepare) -> Result<(), String> {
        super::super::super::worker_host::comment_task(self, c, ask, prepare)
    }
    fn comment_ended(&self, c: &Context, end: &Ended) -> Result<(), String> {
        super::super::super::worker_host::comment_ended(self, c, end)
    }
    fn track(&self, c: &Context, request: &str, turn: &str, named: &[u64]) -> Result<u32, String> {
        super::super::super::worker_host::track_request(self, c, request, turn, named)
    }
    fn open_work(&self, c: &Context) -> Result<Vec<Open>, String> {
        next_move::open_work(self, c)
    }
    fn ask_next(&self, c: &Context, task: (u32, u64), question: &str) -> Result<(), String> {
        next_move::ask_next(self, c, task, question)
    }
    fn wait_for_turns(&self, c: &Context, turns: &[(u32, u64)]) {
        next_move::wait_for_turns(self, c, turns);
    }
    #[cfg(unix)]
    fn bridge_available(&self) -> bool {
        crate::modules::control::bot::executable(self).is_some()
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    fn cli_only(&self, engine: ChatEngine) -> bool {
        launch::cli_only(engine)
    }
    fn catalog(&self) -> Vec<ChatEngine> {
        context::catalog(self)
    }
    fn policy(&self, c: &Context, engine: ChatEngine) -> Result<context::Policy, String> {
        context::policy(self, c, engine)
    }
    fn work(&self, c: &Context) -> Result<context::Work, String> {
        context::work(self, c)
    }
    fn worker_models(&self, c: &Context) -> serde_json::Value {
        let names = |engine: ChatEngine| {
            let names = registry::models::worker_names(c, engine.id(), false)?;
            Some((engine.id().to_owned(), serde_json::json!(names)))
        };
        let rows: serde_json::Map<_, _> = self.catalog().into_iter().filter_map(names).collect();
        rows.into()
    }
    fn warm_models(&self, c: &Context) {
        registry::models::warm(c, &self.catalog());
    }
    fn notes(&self, c: &Context) -> Result<String, String> {
        context::notes(c)
    }
    fn terminal(&self, c: &Context) -> bool {
        access::terminal(self, c)
    }
    // A passive wait does not depend on a model being installed.
    fn wait_access(&self, c: &Context, _: ChatEngine, action: &ChatAction) -> bool {
        access::check(self, c, action).is_ok()
    }
    fn installed(&self, c: &Context, engine: ChatEngine) -> bool {
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if access::full(c) {
            return full::binary(engine).is_some();
        }
        let _ = c;
        self.available(engine)
    }
    fn available(&self, engine: ChatEngine) -> bool {
        engine.entry().is_some_and(|e| e.stream && (e.available)())
    }
    fn current(&self, c: &Context, action: &ChatAction) -> bool {
        !super::super::super::session_ending()
            && self
                .state::<WorkspaceService>()
                .with_session(|session| {
                    let (meta, root) = local_root(&session.model, &c.space.id)?;
                    let pref = meta.orchestration.unwrap_or_default();
                    Ok(session.path == c.workspace
                        && root == c.space.root
                        && space_allows(meta.orchestration, action)
                        && u64::from(pref.activation_epoch) == c.activation
                        && match &c.caller {
                            Caller::Desktop(label) => meta.window() == label,
                            Caller::Browser(scope) => {
                                scope.space_ids.contains(&meta.id)
                                    && self
                                        .state::<WebRemoteState>()
                                        .devices()
                                        .orchestration_grant(
                                            &scope.device_id,
                                            scope.grant_epoch,
                                            &meta.id,
                                        )
                                        .is_some_and(|g| permitted(&g, action))
                            }
                        })
                })
                .unwrap_or(false)
    }
    fn begin(&self, job: &Job) -> Result<(), String> {
        lifecycle::begin(self, &job.key, &job.context.caller, job.automatic)
    }
    fn start(&self, job: &Job) -> Result<Box<dyn Stream>, String> {
        let entry = job.engine.entry().ok_or(STALE)?;
        if selection::policy(self, &job.context, job.engine, job.policy.model.clone())?
            != job.policy
            || !job.authorized(self)
        {
            return Err(STALE.into());
        }
        let mut input = engine::Prompt::from(job.input.as_str());
        if let Some(value) = &job.effort {
            if entry.checks_effort {
                registry::models::validate_effort(
                    &job.context,
                    job.engine,
                    job.policy.model.as_deref(),
                    value,
                )?;
            }
            input.effort = Some(value.clone());
        }
        if !job.images.is_empty() {
            engine::check_images(&job.context, job.engine, job.policy.model.as_deref())?;
            input.images = journal::open(&job.context.workspace, &job.context.space)?
                .images(&job.key.turn, &job.images)?;
            if input.text.trim().is_empty() {
                input.text = "Describe the attached images.".into();
            }
            if !job.authorized(self) {
                return Err(STALE.into());
            }
        }
        let bridge = registry::bridge(
            self,
            &job.key,
            entry,
            job.policy.mcp,
            job.automatic,
            (job.review.clone(), job.about),
            job.include_memory
                && self.bridge_available()
                && self.current(&job.context, &job.memory_permission()),
        )?;
        let request = Start {
            app: Some(self.clone()),
            key: job.key.clone(),
            model: job.policy.model.clone(),
            context: input.context(job.extra.clone()),
            input,
            resume: job.resume.clone(),
            bridge,
        };
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if job.policy.full {
            return full::start(job.engine, request);
        }
        (entry.adapter)(request)
    }
    fn revoke(&self, key: &TurnKey) -> Result<(), String> {
        lifecycle::end(self, key)
    }
    fn notify(&self, space: &SpaceKey, change: &ChatChanged) {
        publish(self, space, change);
        chat_state::follow(self, space);
    }
    fn settled(&self, space: &SpaceKey) {
        super::super::super::usage::record_chat(self, space);
        chat_state::follow(self, space);
    }
}
