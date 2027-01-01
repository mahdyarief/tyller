//! One ACP subprocess and one fresh session per turn. No client file,
//! terminal, authentication or permission capabilities are advertised.
use super::{
    codex::{launcher::Bridge, process::Transport, IsolatedLauncher},
    engine::{EngineEvent as Event, Outcome, Request, Stream},
    instructions::Instructions,
    launch, registry, ChatEngine, ChatModel,
};
use serde_json::{json, Value};
use std::{
    process::Command,
    time::{Duration, Instant},
};

mod activity;
use activity::update;
pub(super) mod antigravity;
mod client;
pub(super) mod commandcode;
mod effort;
pub(super) mod kilo;
pub(super) mod opencode;
const INVALID: &str = "invalid_engine_response";
const DENIED: &str = "engine_operation_denied";
const STALE: &str = "model_unavailable";

/// What an ACP engine does differently from the rest.
pub(super) struct Traits {
    /// After `acp`, in Full.
    pub full_args: &'static [&'static str],
    pub gateway: Option<Gateway>,
}
/// Models from a public gateway without a login.
pub(super) struct Gateway {
    pub default_model: &'static str,
    /// The Limited supervisor lists the only models it allows in this file.
    pub free: &'static str,
}
pub(super) const PLAIN: Traits = Traits {
    full_args: &[],
    gateway: None,
};
fn traits(engine: ChatEngine) -> &'static Traits {
    engine.entry().and_then(|e| e.acp).unwrap_or(&PLAIN)
}

pub(super) fn start_for(engine: ChatEngine, request: Request) -> Result<Box<dyn Stream>, String> {
    let app = request.app.ok_or("engine_unavailable")?;
    if request.resume.is_some() {
        return Err(DENIED.into());
    }
    let (program, dir) = launch::acp(engine).prepare(&request.key)?;
    let bridge = request
        .bridge
        .map(|proof| proof.launch(&app).map(Bridge))
        .transpose()?;
    open_prompt(
        engine,
        program,
        dir,
        bridge,
        request.model,
        request.context,
        request.input,
    )
}

pub(super) fn open_prompt(
    engine: ChatEngine,
    program: std::path::PathBuf,
    dir: tempfile::TempDir,
    bridge: Option<Bridge>,
    model: Option<String>,
    context: String,
    input: super::engine::Prompt,
) -> Result<Box<dyn Stream>, String> {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir.path().join("work"));
    let rules = Instructions::place(engine, context, dir.path(), None, &mut cmd)?;
    let mut session = Session::open(engine, cmd, bridge, Some(dir), model, Some(input))?;
    session.rules = Some(rules);
    Ok(Box::new(session))
}

pub(super) fn full(l: super::full::Launch) -> Result<Box<dyn Stream>, String> {
    let (engine, mut cmd) = (l.engine, l.cmd);
    let rules = Instructions::place(engine, l.context, l.dir.path(), Some(&l.binary), &mut cmd)?;
    let (dir, input) = (Some(l.dir), Some(l.input));
    let mut session = Session::launch(engine, cmd, l.bridge, dir, l.model, input, true)?;
    session.rules = Some(rules);
    Ok(Box::new(session))
}

pub(super) fn probe(
    engine: ChatEngine,
    cmd: Command,
    model: Option<String>,
    full: bool,
) -> Result<Vec<ChatModel>, String> {
    let mut session = Session::launch(engine, cmd, None, None, model, None, full)?;
    // A gateway sends a new catalogue to every disposable home. A cold
    // session/new can exceed the local discovery budget.
    if traits(engine).gateway.is_none() {
        session.deadline = Instant::now() + Duration::from_secs(8);
    }
    while session.phase != Phase::Done {
        session.next(Duration::from_millis(40))?;
    }
    Ok(session.models)
}

#[derive(PartialEq, Clone, Copy)]
enum Phase {
    Initialize = 1,
    New,
    Select,
    Prompt,
    Done,
    Effort,
    Mode,
}

struct Session {
    tracker: super::context_events::Tracker,
    meter: super::reply_stats::Meter,
    initial: Option<Value>,
    paragraph: u64,
    tools: activity::Tools,
    engine: ChatEngine,
    io: Transport,
    bridge: Option<Bridge>,
    cancelled: bool,
    _dir: Option<tempfile::TempDir>,
    cwd: String,
    phase: Phase,
    deadline: Instant,
    session: String,
    model: Option<String>,
    models: Vec<ChatModel>,
    image_capable: bool,
    prompt: Option<super::engine::Prompt>,
    rules: Option<Instructions>,
}

mod selection;
#[cfg(test)]
use selection::catalog;
use selection::model_config;
impl Session {
    fn open(
        engine: ChatEngine,
        cmd: Command,
        bridge: Option<Bridge>,
        dir: Option<tempfile::TempDir>,
        model: Option<String>,
        prompt: Option<super::engine::Prompt>,
    ) -> Result<Self, String> {
        Self::launch(engine, cmd, bridge, dir, model, prompt, false)
    }
    fn launch(
        engine: ChatEngine,
        mut cmd: Command,
        mut bridge: Option<Bridge>,
        dir: Option<tempfile::TempDir>,
        model: Option<String>,
        prompt: Option<super::engine::Prompt>,
        full: bool,
    ) -> Result<Self, String> {
        let cwd = cmd
            .get_current_dir()
            .filter(|p| p.is_absolute())
            .and_then(|p| p.to_str())
            .ok_or(DENIED)?
            .to_owned();
        if !full {
            if let Some(b) = &mut bridge {
                b.attach(&mut cmd)?;
            }
        }
        cmd.arg("acp");
        if full {
            cmd.args(traits(engine).full_args);
        }
        let mut s = Self {
            initial: None,
            paragraph: 0,
            tracker: Default::default(),
            meter: Default::default(),
            tools: activity::Tools::default(),
            image_capable: false,
            engine,
            io: if full {
                Transport::owned(cmd)?
            } else {
                Transport::open(cmd)?
            },
            bridge,
            cancelled: false,
            _dir: dir,
            cwd,
            phase: Phase::Initialize,
            deadline: Instant::now() + Duration::from_secs(30),
            session: String::new(),
            model,
            models: vec![],
            prompt,
            rules: None,
        };
        s.send(
            Phase::Initialize,
            "initialize",
            json!({"protocolVersion":1,"clientCapabilities":{}}),
        )?;
        Ok(s)
    }

    fn message(&self, user: &str) -> String {
        match &self.rules {
            Some(rules) => rules.message(user),
            None => user.to_owned(),
        }
    }

    fn agent(&self) -> Option<&'static str> {
        self.rules.as_ref()?.agent(self.initial.as_ref()?)
    }

    fn send(&mut self, phase: Phase, method: &str, params: Value) -> Result<(), String> {
        self.phase = phase;
        self.io
            .send(json!({"jsonrpc":"2.0","id":phase as u8,"method":method,"params":params}))
    }

    fn handle(&mut self, v: Value) -> Result<Option<Event>, String> {
        if v["jsonrpc"] != "2.0" {
            return Err(INVALID.into());
        }
        if v.get("method").is_some() {
            if v.get("id").is_some() {
                return self.refuse_request(&v);
            }
            if v["method"] != "session/update" {
                return Ok(None);
            }
            if self.phase == Phase::New {
                return Ok(None);
            }
            if v["params"]["sessionId"] != self.session {
                if matches!(
                    v["params"]["update"]["sessionUpdate"].as_str(),
                    Some("compaction_update" | "compaction_summary_chunk")
                ) {
                    return Ok(None);
                }
                return Err(INVALID.into());
            }
            if self.phase != Phase::Prompt {
                return Ok(None);
            }
            let frame = &v["params"]["update"];
            self.meter.acp(frame);
            self.tracker.acp(frame);
            let event = update(
                frame,
                self.io.full || self.bridge.is_some(),
                &mut self.paragraph,
            )?;
            return Ok(event.map(|e| self.tools.progress(frame, e)));
        }
        if v["id"] != self.phase as u8 {
            return Err(INVALID.into());
        }
        if !v["error"].is_null() {
            if self.phase == Phase::Effort {
                return Err(super::effort::REFUSED.into());
            }
            // Our own agent was refused. The rules go into the message then.
            if self.phase == Phase::Mode && self.agent().is_some() {
                let initial = self.initial.take().ok_or(INVALID)?;
                return self.select(&initial);
            }
            let mut reason =
                (self.engine.entry().expect("registered adapter").failure)(&v["error"]);
            // The anonymous gateway can return a generic ACP auth error for an unavailable route.
            if traits(self.engine).gateway.is_some()
                && matches!(self.phase, Phase::Select | Phase::Prompt)
                && reason != "quota_exhausted"
            {
                reason = STALE.to_owned();
            }
            // A JSON-RPC error is the final reply for this request. Sending
            // cancel afterwards and waiting for another response hides failures.
            if self.phase == Phase::Prompt {
                self.phase = Phase::Done;
                return Ok(Some(Event::Ended(Outcome::Failed(reason))));
            }
            return Err(reason);
        }
        let r = &v["result"];
        match self.phase {
            Phase::Initialize => {
                if r["protocolVersion"] != 1 {
                    return Err("engine_version_failed".into());
                }
                self.image_capable = r["agentCapabilities"]["promptCapabilities"]["image"] == true;
                if !self.image_capable && self.prompt.as_ref().is_some_and(|p| !p.images.is_empty())
                {
                    return Err("images_unsupported".into());
                }
                let mut servers = vec![];
                if self.bridge.is_some() {
                    let path = if self.io.full {
                        self._dir
                            .as_ref()
                            .ok_or(INVALID)?
                            .path()
                            .join("tyller-bridge")
                    } else {
                        "/bin/tyller-bridge".into()
                    };
                    servers.push(json!({"name":"tyller","command":path,"args":[],"env":[]}));
                }
                let mut params = json!({"cwd":self.cwd,"mcpServers":servers});
                if let Some(meta) = self.rules.as_mut().and_then(|rules| rules.meta(r)) {
                    params["_meta"] = meta;
                }
                self.send(Phase::New, "session/new", params)?;
            }
            Phase::New => {
                self.session = r["sessionId"]
                    .as_str()
                    .filter(|s| !s.is_empty() && s.len() <= 256)
                    .ok_or(INVALID)?
                    .into();
                self.initial = Some(r.clone());
                if let Some(agent) = self.agent() {
                    self.send(
                        Phase::Mode,
                        "session/set_config_option",
                        json!({"sessionId":self.session,"configId":"mode","value":agent}),
                    )?;
                    return Ok(None);
                }
                if self.io.full && self.prompt.is_some() {
                    if let Some(mode) = client::bypass(r) {
                        self.send(
                            Phase::Mode,
                            "session/set_mode",
                            json!({"sessionId":self.session,"modeId":mode}),
                        )?;
                        return Ok(None);
                    }
                }
                return self.select(r);
            }
            Phase::Mode => {
                let initial = self.initial.take().ok_or(INVALID)?;
                if let Some(rules) = &mut self.rules {
                    rules.selected(r);
                }
                return self.select(&initial);
            }
            Phase::Select | Phase::Effort => {
                if model_config(r)?["currentValue"].as_str() != self.model.as_deref() {
                    return Err(STALE.into());
                }
                if self.prompt.is_none() {
                    self.advertised(r, &model_config(r)?["currentValue"]);
                    self.phase = Phase::Done;
                    return Ok(None);
                }
                if self.apply_effort(r)? {
                    return Ok(None);
                }
                let input = self.prompt.take().ok_or(INVALID)?;
                if !input.images.is_empty()
                    && model_config(r)?["options"].as_array().is_some_and(|rows| {
                        rows.iter().any(|row| {
                            row["value"].as_str() == self.model.as_deref()
                                && super::ImageSupport::advertised(row)
                                    == super::ImageSupport::Unsupported
                        })
                    })
                {
                    return Err("images_unsupported".into());
                }
                self.io.image_bytes = input.allowance();
                let mut prompt = vec![json!({"type":"text","text":self.message(&input.text)})];
                for image in input.images {
                    prompt.push(json!({"type":"image","data":image.data,"mimeType":image.mime}));
                }
                self.send(
                    Phase::Prompt,
                    "session/prompt",
                    json!({"sessionId":self.session,"prompt":prompt}),
                )?;
                self.meter.start();
                return Ok(Some(Event::Started {
                    thread: "acp".into(),
                    turn: "prompt".into(),
                }));
            }
            Phase::Prompt => {
                self.meter.total(&r["usage"]);
                self.meter.finish();
                self.phase = Phase::Done;
                if let Some(names) = self.rules.as_ref().and_then(Instructions::missing) {
                    log::warn!("{} renamed prompt sections: {names}", self.engine.id());
                }
                return Ok(Some(Event::Ended(match r["stopReason"].as_str() {
                    Some("end_turn") => Outcome::Completed,
                    Some("cancelled") => Outcome::Interrupted,
                    Some("max_tokens" | "max_turn_requests" | "refusal") => {
                        Outcome::Failed("incomplete_reply".into())
                    }
                    _ => return Err(INVALID.into()),
                })));
            }
            Phase::Done => return Err(INVALID.into()),
        }
        Ok(None)
    }
}

impl Stream for Session {
    fn turn_context(&self) -> Option<&super::TurnContext> {
        self.tracker.facts()
    }
    fn stats(&self) -> Option<super::ReplyStats> {
        self.meter.snapshot()
    }
    fn before_prompt(&self) -> bool {
        !matches!(self.phase, Phase::Prompt | Phase::Done)
    }
    fn silent(&self) -> bool {
        self.phase == Phase::Prompt && Instant::now() >= self.deadline
    }
    #[cfg(target_os = "linux")]
    fn exited(&self) -> bool {
        super::engine::exited(&self.io.child)
    }
    fn next(&mut self, timeout: Duration) -> Result<Option<Event>, String> {
        let start = Instant::now();
        loop {
            if Instant::now() >= self.deadline {
                return Err("engine_timeout".into());
            }
            if let Some(step) = self.tools.1.take() {
                return Ok(Some(step));
            }
            if let Some(v) = self.io.frame()? {
                let event = self.handle(v)?;
                if self.phase == Phase::Prompt {
                    self.deadline = Instant::now() + super::engine::SILENCE;
                }
                if event.is_some() || self.phase == Phase::Done {
                    return Ok(event);
                }
            } else {
                std::thread::sleep(
                    Duration::from_millis(3).min(timeout.saturating_sub(start.elapsed())),
                );
            }
            if start.elapsed() >= timeout {
                return Ok(None);
            }
        }
    }

    fn cancel(&mut self) -> Result<(), String> {
        if self.phase == Phase::Prompt && !self.cancelled {
            self.cancelled = true;
            self.io.send(json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":self.session}}))?;
        }
        Ok(())
    }

    fn end(mut self: Box<Self>, timeout: Duration) -> Result<(), String> {
        if self.phase != Phase::Prompt {
            return Ok(());
        }
        self.cancel()?;
        let start = Instant::now();
        while start.elapsed() < timeout {
            if matches!(
                self.next(timeout.saturating_sub(start.elapsed()))?,
                Some(Event::Ended(Outcome::Interrupted))
            ) {
                return Ok(());
            }
        }
        Err("uncertain".into())
    }
}

#[cfg(test)]
mod tests;
