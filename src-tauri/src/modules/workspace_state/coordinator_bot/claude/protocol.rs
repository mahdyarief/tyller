use super::super::engine::{EngineEvent as Event, Outcome};
use serde_json::Value;
use std::collections::VecDeque;

const INVALID: &str = "invalid_engine_response";
const DENIED: &str = "engine_operation_denied";

#[derive(Default)]
pub(super) struct Protocol {
    pub tracker: super::super::context_events::Tracker,
    pub meter: super::super::reply_stats::Meter,
    pub events: VecDeque<Event>,
    session: Option<String>,
    expected: Option<String>,
    chat_only: bool,
    pub full: bool,
    open: bool,
    // Partial events use the position in the whole stream. Claude may then
    // finalize each block separately, with text at position zero every time.
    streaming: Option<u64>,
    pending: VecDeque<String>,
    message: usize,
    last_text: String,
}

fn tool(v: &Value) -> bool {
    v.as_str()
        .and_then(|s| s.strip_prefix("mcp__tyller__"))
        .is_some_and(|name| super::super::policy::bridge_tools().any(|tool| tool == name))
}

// The pinned OpenClaude build lists these bundled descriptions even with
// --disable-slash-commands. The Skill tool, like every other non-bridge tool,
// is still forbidden both in init and in tool_use events.
fn bundled_skills(row: &Value) -> bool {
    const NAMES: [&str; 10] = [
        "update-config",
        "debug",
        "simplify",
        "pdf",
        "batch",
        "skill-doctor",
        "less-permission-prompts",
        "dataviz",
        "auto-mode-setup",
        "loop",
    ];
    row.as_array().is_some_and(|names| {
        names.len() == NAMES.len() && NAMES.iter().all(|name| names.iter().any(|v| v == name))
    })
}

// A streamed call comes again in the finished message with the same ID.
fn call(block: &Value) -> [Event; 2] {
    [
        Event::tool(&block["name"]),
        Event::step(&block["id"], &block["name"]),
    ]
}

fn failure(value: &Value) -> String {
    (super::super::ChatEngine::Claude
        .entry()
        .expect("registered adapter")
        .failure)(value)
}
impl Protocol {
    pub fn new(expected: Option<String>, chat_only: bool) -> Self {
        Self {
            expected,
            chat_only,
            ..Self::default()
        }
    }
    pub fn openclaude(mut self, open: bool) -> Self {
        self.open = open;
        self
    }
    pub fn frame(&mut self, v: Value) -> Result<(), String> {
        let kind = v["type"].as_str().ok_or(INVALID)?;
        if kind == "control_request" {
            return Err(DENIED.into());
        }
        if kind == "system" && v["subtype"] == "compact_boundary" {
            if v["parent_tool_use_id"].is_null()
                && self.session.is_some()
                && self.session.as_deref() == v["session_id"].as_str()
            {
                self.tracker.claude_boundary(&v);
            }
            return Ok(());
        }
        if !v["parent_tool_use_id"].is_null() {
            if self.full {
                return Ok(());
            }
            return Err(INVALID.into());
        }
        if kind == "rate_limit_event" && v["rate_limit_info"]["status"] == "rejected" {
            return Err("quota_exhausted".into());
        }
        if kind == "assistant" && !v["error"].is_null() {
            return Err(failure(&v));
        }
        // Normal profiles emit hook and plugin lifecycle events before init.
        // Only answer-bearing events and init participate in session binding.
        if self.full
            && !(kind == "system" && v["subtype"] == "init")
            && !matches!(
                kind,
                "assistant" | "result" | "stream_event" | "tool_progress"
            )
        {
            return Ok(());
        }
        let sid = v["session_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 256)
            .ok_or(INVALID)?;
        if kind == "system" && v["subtype"] == "init" {
            if !self.full {
                if v["claude_code_version"] != if self.open { "99.0.0" } else { "2.1.358" } {
                    return Err("engine_version_failed".into());
                }
                if ["skills", "memory_paths", "additional_directories"]
                    .iter()
                    .any(|k| {
                        if self.open && *k == "skills" && bundled_skills(&v["skills"]) {
                            return false;
                        }
                        v.get(k)
                            .is_some_and(|a| a.as_array().is_none_or(|a| !a.is_empty()))
                    })
                    || self.expected.as_deref().is_some_and(|s| s != sid)
                    || self.session.is_some()
                    || v["tools"].as_array().is_none_or(|a| {
                        a.is_empty() != self.chat_only || a.iter().any(|t| !tool(t))
                    })
                    || v["mcp_servers"].as_array().is_none_or(|a| {
                        if self.chat_only {
                            return !a.is_empty();
                        }
                        a.len() != 1 || a[0]["name"] != "tyller" || a[0]["status"] != "connected"
                    })
                    || v["plugins"].as_array().is_none_or(|a| !a.is_empty())
                    || v["permissionMode"] != "dontAsk"
                {
                    return Err(DENIED.into());
                }
            }
            self.session = Some(sid.into());
            self.events.push_back(Event::Started {
                thread: sid.into(),
                turn: v["uuid"].as_str().unwrap_or(sid).into(),
            });
            return Ok(());
        }
        if self.session.as_deref() != Some(sid) {
            return Err(INVALID.into());
        }
        if kind == "result" {
            self.meter.result(&v);
            self.tracker.claude_result(&v);
        }
        let item = |index: u64| format!("{}-{index}", self.message);
        match kind {
            "stream_event" => {
                let e = &v["event"];
                match e["type"].as_str() {
                    Some("message_start") => self.meter.start(),
                    Some("message_stop") => self.meter.finish(),
                    _ => (),
                }
                if e["type"] == "content_block_start" || e["type"] == "content_block_stop" {
                    self.streaming = None;
                }
                if e["type"] == "content_block_start"
                    && e["content_block"]["type"] == "tool_use"
                    && !self.full
                    && (self.chat_only || !tool(&e["content_block"]["name"]))
                {
                    return Err(DENIED.into());
                }
                if e["type"] == "content_block_start" {
                    match e["content_block"]["type"].as_str() {
                        Some("thinking") => self.events.push_back(Event::Activity("thinking")),
                        Some("tool_use") => self.events.extend(call(&e["content_block"])),
                        _ => (),
                    }
                }
                if e["type"] == "content_block_delta" && e["delta"]["type"] == "text_delta" {
                    let index = e["index"].as_u64().ok_or(INVALID)?;
                    if self.streaming != Some(index) {
                        self.last_text.clear();
                        self.pending.push_back(item(index));
                        self.streaming = Some(index);
                    }
                    self.last_text
                        .push_str(e["delta"]["text"].as_str().ok_or(INVALID)?);
                    self.events.push_back(Event::Delta {
                        item: self.pending.back().ok_or(INVALID)?.clone(),
                        text: e["delta"]["text"].as_str().ok_or(INVALID)?.into(),
                    });
                }
            }
            "tool_progress" => {
                if !self.full && (self.chat_only || !tool(&v["tool_name"])) {
                    return Err(DENIED.into());
                }
                self.events.push_back(Event::tool(&v["tool_name"]));
            }
            "assistant" => {
                self.meter.assistant(&v["message"]);
                self.tracker.claude_message(&v["message"]);
                for (index, block) in v["message"]["content"]
                    .as_array()
                    .ok_or(INVALID)?
                    .iter()
                    .enumerate()
                {
                    match block["type"].as_str() {
                        Some("text") => {
                            self.last_text = block["text"].as_str().ok_or(INVALID)?.to_owned();
                            self.events.push_back(Event::FinalText {
                                item: self
                                    .pending
                                    .pop_front()
                                    .unwrap_or_else(|| item(index as u64)),
                                text: self.last_text.clone(),
                            })
                        }
                        Some("thinking" | "redacted_thinking") => (),
                        Some("tool_use")
                            if self.full || !self.chat_only && tool(&block["name"]) =>
                        {
                            self.events.extend(call(block));
                        }
                        _ if self.full => (),
                        _ => return Err(DENIED.into()),
                    }
                }
                self.streaming = None;
                self.message += 1;
            }
            "result" => {
                let outcome = if v["is_error"] == false && v["subtype"] == "success" {
                    // An earlier progress announcement is not evidence that
                    // the result was delivered. Avoid echoing the final block.
                    if let Some(text) = v["result"]
                        .as_str()
                        .filter(|s| !s.is_empty() && *s != self.last_text)
                    {
                        self.events.push_back(Event::FinalText {
                            item: self.pending.pop_front().unwrap_or_else(|| item(0)),
                            text: text.into(),
                        });
                    }
                    Outcome::Completed
                } else {
                    Outcome::Failed(failure(&v))
                };
                self.events.push_back(Event::Ended(outcome));
            }
            "system" | "user" | "rate_limit_event" => (),
            _ if self.full => (),
            _ => return Err(INVALID.into()),
        }
        Ok(())
    }
}
