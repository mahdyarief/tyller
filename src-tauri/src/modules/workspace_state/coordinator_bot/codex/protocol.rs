use super::super::engine::Prompt;
use super::super::engine::{EngineEvent as Event, Outcome};
use super::{process::Transport, Stream};
use serde_json::{json, Value};
use std::{
    collections::{HashSet, VecDeque},
    time::{Duration, Instant},
};

const INVALID: &str = "invalid_engine_response";
const DENIED: &str = "engine_operation_denied";

const MODEL: &str = "model_unavailable";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Init,
    Models,
    Thread,
    Startup,
    Inventory,
    Turn,
    Running,
}

pub(super) struct Session {
    io: Transport,
    phase: Phase,
    chat_only: bool,
    pages: u8,
    expected_model: String,
    thread: String,
    turn: String,
    model: Option<String>,
    context: String,
    input: Prompt,
    early: VecDeque<Value>,
    commentary_only: bool,
    finalized: HashSet<String>,
    pending: VecDeque<Event>,
    deadline: Instant,
    ended: bool,
    cancelled: bool,
}

fn id(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .ok_or_else(|| INVALID.into())
}

pub(super) const CODE_MODE_DISABLED: &str = concat!(
    "Code Mode is unavailable because code-mode host is disabled. ",
    "Code mode will fail closed; enable `features.code_mode_host` and install `codex-code-mode-host`."
);

fn bridge_item(item: &Value) -> bool {
    item["type"] == "mcpToolCall"
        && item["server"] == "tyller"
        && item["tool"]
            .as_str()
            .is_some_and(|tool| super::super::policy::bridge_tools().any(|name| name == tool))
}

fn failure(value: &Value) -> String {
    (super::super::ChatEngine::Codex
        .entry()
        .expect("registered adapter")
        .failure)(value)
}

impl Session {
    pub(super) fn open(
        mut io: Transport,
        chat_only: bool,
        model: Option<String>,
        context: String,
        input: Prompt,
    ) -> Result<Self, String> {
        io.send(json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"tyller","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":false}
        }}))?;
        Ok(Self {
            io,
            chat_only,
            model,
            context,
            input,
            phase: Phase::Init,
            pages: 0,
            expected_model: String::new(),
            thread: String::new(),
            turn: String::new(),
            early: VecDeque::new(),
            pending: VecDeque::new(),
            commentary_only: false,
            finalized: HashSet::new(),
            deadline: Instant::now() + Duration::from_secs(30),
            ended: false,
            cancelled: false,
        })
    }

    fn reply(&mut self, v: Value) -> Result<(), String> {
        let expected = match self.phase {
            Phase::Init => 1,
            Phase::Models => 5,
            Phase::Thread => 2,
            Phase::Inventory => 6,
            Phase::Turn => 3,
            _ => return Err(INVALID.into()),
        };
        if v["id"].as_u64() != Some(expected) {
            return Err(INVALID.into());
        }
        if !v["error"].is_null() {
            return Err(failure(&v["error"]));
        }
        let r = &v["result"];
        match self.phase {
            Phase::Init => {
                let agent = id(&r["userAgent"])?;
                if agent.split_whitespace().next() != Some("tyller/0.180.0") {
                    return Err("engine_version_failed".into());
                }
                self.io.send(json!({"method":"initialized","params":{}}))?;
                self.phase = Phase::Models;
                self.io.send(json!({"id":5,"method":"model/list","params":{"includeHidden":false,"limit":100}}))?;
            }
            Phase::Models => {
                self.pages += 1;
                let selected = r["data"].as_array().ok_or(INVALID)?.iter().find(|row| {
                    row["hidden"] == false
                        && match self.model.as_deref() {
                            Some(name) => row["model"] == name,
                            None => row["isDefault"] == true,
                        }
                });
                let Some(row) = selected else {
                    if self.pages < 8 && r["nextCursor"].is_string() {
                        return self.io.send(json!({"id":5,"method":"model/list","params":{"includeHidden":false,"limit":100,"cursor":r["nextCursor"]}}));
                    }
                    return Err(MODEL.into());
                };
                if !self.input.images.is_empty()
                    && super::super::ImageSupport::advertised(row)
                        == super::super::ImageSupport::Unsupported
                {
                    return Err("images_unsupported".into());
                }
                if self
                    .input
                    .effort
                    .as_ref()
                    .is_some_and(|v| !super::super::effort::model(row, true).0.contains(v))
                {
                    return Err(super::super::effort::REFUSED.into());
                }
                self.expected_model = id(&row["model"])?.into();
                let mut params = json!({
                    "threadSource":"user","ephemeral":true,"sandbox":"read-only","approvalPolicy":"never",
                    "config":{
                        "apps":{"_default":{"enabled":false}},
                        "plugins":{},"web_search":"disabled",
                        "features":{"shell_tool":false,"apps":false,"plugins":false,"unified_exec":false,"hooks":false}
                    },
                    "developerInstructions":format!("Use only Tyller tools via functions.exec, for example text(await tools.mcp__tyller__task_list({{}})). Never use native agents or file edits.\n{}",self.context)
                });
                if let Some(model) = &self.model {
                    params["model"] = json!(model);
                }
                if self.chat_only {
                    params["developerInstructions"] = json!(format!(
                        "Answer without tools. Never use native agents or file edits.\n{}",
                        self.context
                    ));
                    params["config"]["mcp_servers"] = json!({});
                } else {
                    params["config"]["mcp_servers.tyller.command"] = json!("tyller-bridge");
                    params["config"]["mcp_servers.tyller.args"] = json!([]);
                    params["config"]["mcp_servers.tyller.required"] = json!(true);
                    // Only the private bridge can admit these calls. The host checks
                    // each grant and any human decision before an effect.
                    for tool in super::super::policy::bridge_tools() {
                        params["config"]
                            [format!("mcp_servers.tyller.tools.{tool}.approval_mode")] =
                            json!("approve");
                    }
                }
                self.phase = Phase::Thread;
                self.io
                    .send(json!({"id":2,"method":"thread/start","params":params}))?;
            }
            Phase::Thread => {
                self.phase = Phase::Startup;
                self.thread = id(&r["thread"]["id"])?.into();
                if r["model"] != self.expected_model {
                    return Err(MODEL.into());
                }
                if r["sandbox"]["type"] != "readOnly"
                    || r["sandbox"]["networkAccess"] != false
                    || r["approvalPolicy"] != "never"
                    || r["instructionSources"]
                        .as_array()
                        .is_none_or(|sources| !sources.is_empty())
                {
                    return Err(DENIED.into());
                }
                if self.chat_only {
                    return self.inventory();
                }
            }
            Phase::Inventory => {
                let servers = r["data"].as_array().ok_or(INVALID)?;
                if !r["nextCursor"].is_null()
                    || if self.chat_only {
                        !servers.is_empty()
                    } else {
                        servers.len() != 1
                            || servers[0]["name"] != "tyller"
                            || servers[0]["runtimeStatus"] != "connected"
                            || !servers[0]["toolsError"].is_null()
                            || servers[0]["tools"].as_object().is_none_or(|tools| {
                                (!tools.contains_key("task_list")
                                    && !tools.contains_key("memory_list"))
                                    || tools.iter().any(|(name, t)| {
                                        t["name"] != *name
                                            || !super::super::policy::bridge_tools()
                                                .any(|tool| tool == name)
                                    })
                            })
                    }
                {
                    return Err(DENIED.into());
                }
                self.phase = Phase::Turn;
                self.io.image_bytes = self.input.allowance();
                let mut input =
                    vec![json!({"type":"text","text":self.input.text,"text_elements":[]})];
                for image in self.input.images.drain(..) {
                    input.push(json!({"type":"image","url":format!("data:{};base64,{}",image.mime,image.data)}));
                }
                let mut params = json!({"threadId":self.thread,
                    "input":input,
                    "approvalPolicy":"never","sandboxPolicy":{"type":"readOnly","networkAccess":false}
                });
                if let Some(level) = &self.input.effort {
                    params["effort"] = json!(level);
                }
                self.io
                    .send(json!({"id":3,"method":"turn/start","params":params}))?;
            }
            Phase::Turn => {
                self.phase = Phase::Running;
                self.turn = id(&r["turn"]["id"])?.into();
                self.pending.push_back(Event::Started {
                    thread: self.thread.clone(),
                    turn: self.turn.clone(),
                });
                self.deadline = Instant::now() + Duration::from_secs(600);
            }
            _ => return Err(INVALID.into()),
        }
        Ok(())
    }

    fn inventory(&mut self) -> Result<(), String> {
        self.phase = Phase::Inventory;
        self.io
            .send(json!({"id":6,"method":"mcpServerStatus/list","params":{
                "threadId":self.thread,"detail":"toolsAndAuthOnly"
            }}))
    }

    fn item(&mut self, item: &Value, done: bool) -> Result<(), String> {
        match item["type"].as_str() {
            Some("agentMessage") if done => {
                let key = id(&item["id"])?;
                if self.finalized.len() >= 1024 {
                    return Err(INVALID.into());
                }
                if self.finalized.insert(key.into()) {
                    self.commentary_only = item["phase"] == "commentary";
                    self.pending.push_back(Event::FinalText {
                        item: key.into(),
                        text: item["text"].as_str().ok_or(INVALID)?.into(),
                    });
                }
            }
            Some("reasoning") if !done => self.pending.push_back(Event::Activity("thinking")),
            Some("agentMessage" | "userMessage" | "reasoning" | "plan") => (),
            _ if !self.chat_only && bridge_item(item) => {
                self.pending.push_back(if done {
                    Event::Activity("working")
                } else {
                    Event::tool(&item["tool"])
                });
            }
            _ => return Err(DENIED.into()),
        }
        Ok(())
    }

    fn handle(&mut self, v: Value) -> Result<(), String> {
        if v.get("method").is_none() {
            return self.reply(v);
        }
        if let Some(request) = v.get("id") {
            if request.is_number() || request.as_str().is_some_and(|s| s.len() <= 128) {
                // A peer that already closed stdin cannot change the denial into a transport error.
                let _ = self
                    .io
                    .send(json!({"id":request,"error":{"code":-32601,"message":"Denied"}}));
            }
            return Err(DENIED.into());
        }
        let method = v["method"].as_str().ok_or(INVALID)?;
        let p = &v["params"];
        match method {
            "mcpServer/startupStatus/updated" => {
                if self.phase != Phase::Startup
                    || p["threadId"] != self.thread
                    || p["name"] != "tyller"
                    || !p["error"].is_null()
                {
                    return Err(DENIED.into());
                }
                match p["status"].as_str() {
                    Some("starting") => return Ok(()),
                    Some("ready") => return self.inventory(),
                    _ => return Err(DENIED.into()),
                }
            }
            "warning" if p["message"] == CODE_MODE_DISABLED => {
                return Err("engine_code_host_failed".into())
            }
            // A fallback model description can change which tools are exposed.
            "warning"
                if p["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("Model metadata for ")) =>
            {
                // No usable model exists. Drop the process group immediately,
                // preserving the actionable error even without an interrupt ack.
                self.ended = true;
                return Err(MODEL.into());
            }
            "remoteControl/status/changed" => {
                return if p["status"] == "disabled" {
                    Ok(())
                } else {
                    Err(DENIED.into())
                };
            }
            "thread/started"
            | "thread/status/changed"
            | "thread/tokenUsage/updated"
            | "account/updated"
            | "account/rateLimits/updated" => return Ok(()),
            "item/started" | "item/completed"
                if (self.chat_only || !bridge_item(&p["item"]))
                    && !matches!(
                        p["item"]["type"].as_str(),
                        Some("agentMessage" | "userMessage" | "reasoning" | "plan")
                    ) =>
            {
                return Err(DENIED.into())
            }
            _ => (),
        }
        if self.phase == Phase::Turn && self.early.len() < 32 {
            self.early.push_back(v);
            return Ok(());
        }
        if self.phase != Phase::Running || p["threadId"] != self.thread {
            return Err(INVALID.into());
        }
        let turn = if matches!(method, "turn/started" | "turn/completed") {
            &p["turn"]["id"]
        } else {
            &p["turnId"]
        };
        if turn != &self.turn {
            return Err(INVALID.into());
        }
        match method {
            "turn/started"
            | "turn/moderationMetadata"
            | "model/verification"
            | "model/safetyBuffering/updated"
            | "item/mcpToolCall/progress"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta"
            | "item/reasoning/summaryPartAdded" => (),
            "item/started" | "item/completed" => {
                self.item(&p["item"], method == "item/completed")?
            }
            "item/agentMessage/delta" => {
                let key = id(&p["itemId"])?;
                if !self.finalized.contains(key) {
                    self.pending.push_back(Event::Delta {
                        item: key.into(),
                        text: p["delta"].as_str().ok_or(INVALID)?.into(),
                    });
                }
            }
            "turn/completed" => {
                let t = &p["turn"];
                if let Some(items) = t["items"].as_array() {
                    for item in items {
                        self.item(item, true)?
                    }
                }
                let outcome = match t["status"].as_str() {
                    Some("completed") if self.commentary_only => {
                        Outcome::Failed("incomplete_reply".into())
                    }
                    Some("completed") => Outcome::Completed,
                    Some("interrupted") => Outcome::Interrupted,
                    Some("failed") => Outcome::Failed(failure(&t["error"])),
                    _ => return Err(INVALID.into()),
                };
                self.pending.push_back(Event::Ended(outcome));
                self.ended = true;
            }
            "error" => return Err(failure(&p["error"])),
            _ => return Err(DENIED.into()),
        }
        Ok(())
    }
}

impl Stream for Session {
    fn before_prompt(&self) -> bool {
        !matches!(self.phase, Phase::Turn | Phase::Running)
    }
    #[cfg(target_os = "linux")]
    fn exited(&self) -> bool {
        super::super::engine::exited(&self.io.child)
    }
    fn next(&mut self, timeout: Duration) -> Result<Option<Event>, String> {
        let begin = Instant::now();
        loop {
            if self.cancelled {
                return Err("cancelled".into());
            }
            if let Some(event) = self.pending.pop_front() {
                return Ok(Some(event));
            }
            if self.ended || Instant::now() >= self.deadline {
                return Err("engine_timeout".into());
            }
            let early = if self.phase == Phase::Running {
                self.early.pop_front()
            } else {
                None
            };
            if let Some(v) = early {
                self.handle(v)?
            } else if let Some(v) = self.io.frame()? {
                self.handle(v)?
            } else {
                std::thread::sleep(
                    Duration::from_millis(3).min(timeout.saturating_sub(begin.elapsed())),
                )
            }
            if begin.elapsed() >= timeout {
                return Ok(None);
            }
        }
    }

    fn cancel(&mut self) -> Result<(), String> {
        if !self.cancelled && !self.ended && self.phase == Phase::Running {
            self.cancelled = true;
            self.io.send(json!({"id":4,"method":"turn/interrupt","params":{"threadId":self.thread,"turnId":self.turn}}))?;
        } else {
            self.cancelled = true
        }
        Ok(())
    }

    fn end(mut self: Box<Self>, timeout: Duration) -> Result<(), String> {
        if self.ended || !matches!(self.phase, Phase::Turn | Phase::Running) {
            return Ok(());
        }
        self.cancel()?;
        let begin = Instant::now();
        while begin.elapsed() < timeout {
            if let Some(v) = self.io.frame()? {
                let p = &v["params"];
                if v["method"] == "turn/completed"
                    && p["threadId"] == self.thread
                    && p["turn"]["id"] == self.turn
                    && p["turn"]["status"] == "interrupted"
                {
                    return Ok(());
                }
            } else {
                std::thread::sleep(Duration::from_millis(3))
            }
        }
        Err("uncertain".into())
    }
}
