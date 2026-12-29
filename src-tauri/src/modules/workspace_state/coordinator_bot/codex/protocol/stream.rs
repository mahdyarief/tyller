use super::*;

impl Stream for Session {
    fn turn_context(&self) -> Option<&super::super::super::TurnContext> {
        self.tracker.facts()
    }
    fn stats(&self) -> Option<super::super::super::ReplyStats> {
        self.meter.snapshot()
    }
    fn before_prompt(&self) -> bool {
        !matches!(self.phase, Phase::Turn | Phase::Running)
    }
    fn silent(&self) -> bool {
        self.phase == Phase::Running && !self.ended && Instant::now() >= self.deadline
    }
    #[cfg(target_os = "linux")]
    fn exited(&self) -> bool {
        super::super::super::engine::exited(&self.io.child)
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
                self.handle(v)?;
                if self.phase == Phase::Running {
                    self.deadline = Instant::now() + super::super::super::engine::SILENCE;
                }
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

pub(super) fn step(item: &Value) -> Option<Event> {
    let name = match item["type"].as_str()? {
        "mcpToolCall" | "dynamicToolCall" => item["tool"].clone(),
        "commandExecution" => json!("Command"),
        "fileChange" => json!("Edit"),
        "webSearch" => json!("web_search"),
        "imageView" => json!("Vision"),
        "collabAgentToolCall" | "collabToolCall" => json!("Agent"),
        "imageGeneration" => Value::Null,
        _ => return None,
    };
    Some(Event::step(&item["id"], &name))
}

impl Session {
    pub(super) fn observe_context(&mut self, v: Value) {
        if self.phase == Phase::Turn && self.early.len() < 32 {
            self.early.push_back(v);
            return;
        }
        let p = &v["params"];
        let legacy = v["method"] == "thread/compacted" && p["turnId"].is_null();
        if self.phase != Phase::Running
            || p["threadId"] != self.thread
            || (!legacy && p["turnId"] != self.turn)
        {
            return;
        }
        match v["method"].as_str() {
            Some("thread/tokenUsage/updated") => {
                self.meter.total(&p["tokenUsage"]["total"]);
                self.tracker.codex_usage(&p["tokenUsage"]);
            }
            Some("thread/compacted") => self.tracker.codex_legacy(),
            _ => self
                .tracker
                .codex_item(&p["item"], v["method"] == "item/completed"),
        }
    }
    pub(super) fn item(&mut self, item: &Value, done: bool) -> Result<(), String> {
        match item["type"].as_str() {
            Some("contextCompaction") => self.tracker.codex_item(item, done),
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
                    if let Some(phase @ ("commentary" | "final_answer")) = item["phase"].as_str() {
                        self.pending.push_back(Event::Phase {
                            item: key.into(),
                            answer: phase == "final_answer",
                        });
                    }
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
            _ if self.io.full => self.pending.push_back(match item["type"].as_str() {
                Some("fileChange") if !done => Event::Tool("Edit"),
                Some("commandExecution") if !done => Event::Tool("Shell"),
                _ => Event::Activity("working"),
            }),
            _ => return Err(DENIED.into()),
        }
        Ok(())
    }
}
