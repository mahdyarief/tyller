use super::*;

impl Host for AppHandle {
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
    fn notes(&self, c: &Context) -> Result<String, String> {
        context::notes(c)
    }
    fn available(&self, engine: ChatEngine) -> bool {
        if engine == ChatEngine::Freebuff {
            return self
                .state::<tyller_state::settings_store::SettingsStore>()
                .read_settings(crate::modules::agent_command::freebuff_program)
                .is_some_and(|program| {
                    crate::modules::agent_adapters::executable(program, None).is_ok()
                });
        }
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
        let bridge = registry::bridge(
            self,
            &job.key,
            entry,
            job.policy.mcp,
            job.automatic,
            job.review.clone(),
            job.include_memory
                && self.bridge_available()
                && self.current(&job.context, &job.memory_permission()),
        )?;
        (entry.adapter)(Start {
            app: Some(self.clone()),
            key: job.key.clone(),
            model: job.policy.model.clone(),
            input: job.input.clone(),
            context: job.extra.clone(),
            resume: job.resume.clone(),
            bridge,
        })
    }
    fn revoke(&self, key: &TurnKey) -> Result<(), String> {
        lifecycle::end(self, key)
    }
    fn notify(&self, space: &SpaceKey, change: &ChatChanged) {
        publish(self, space, change)
    }
}
