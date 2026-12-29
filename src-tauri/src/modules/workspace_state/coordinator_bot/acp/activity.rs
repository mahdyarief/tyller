use super::*;

#[cfg(test)]
mod steps_tests;

// Tool titles are optional on progress frames. Keep only bounded, transient
// correlation keys and known names. Never publish raw input, output or titles.
#[derive(Default)]
pub(super) struct Tools(
    std::collections::HashMap<String, &'static str>,
    pub(super) Option<Event>,
);

// Titles are often the whole command. The kind is a closed list.
fn step(frame: &Value) -> Event {
    let mut step = Event::step(&frame["toolCallId"], &frame["title"]);
    if let Event::Step { label, .. } = &mut step {
        if *label == "tool" {
            *label = match frame["kind"].as_str() {
                Some("read") => "Read",
                Some("edit") => "Edit",
                Some("execute") => "Shell",
                Some("search") => "Search",
                Some("fetch") => "Fetch",
                _ => "tool",
            };
        }
    }
    step
}

impl Tools {
    pub(super) fn progress(&mut self, frame: &Value, event: Event) -> Event {
        if matches!(
            frame["sessionUpdate"].as_str(),
            Some("tool_call" | "tool_call_update")
        ) {
            self.1 = Some(step(frame));
        }
        let Some(id) = frame["toolCallId"].as_str().filter(|s| s.len() <= 256) else {
            return event;
        };
        let finished = matches!(frame["status"].as_str(), Some("completed" | "failed"));
        let previous = if finished || frame["sessionUpdate"] == "tool_call" {
            self.0.remove(id)
        } else {
            self.0.get(id).copied()
        };
        if finished {
            return self
                .0
                .values()
                .next()
                .copied()
                .map_or(Event::Activity("working"), Event::Tool);
        }
        match event {
            Event::Tool(name) if self.0.len() < 64 => {
                self.0.insert(id.to_owned(), name);
                Event::Tool(name)
            }
            Event::Activity("tool") if frame["sessionUpdate"] == "tool_call_update" => {
                previous.map_or(event, Event::Tool)
            }
            _ => event,
        }
    }
}

#[test]
fn titles_never_expose_arguments_and_updates_keep_the_matching_name() {
    let mut tools = Tools::default();
    for (id, title, name) in [
        ("a", "mcp__tyller__task_list", "task_list"),
        ("b", "Search: private", "Search"),
        ("c", "vision", "Vision"),
    ] {
        let frame = json!({"sessionUpdate":"tool_call","toolCallId":id,"title":title});
        let event = update(&frame, true, &mut 0).unwrap().unwrap();
        assert!(matches!(tools.progress(&frame,event),Event::Tool(tool) if tool==name));
    }
    let running =
        json!({"sessionUpdate":"tool_call_update","toolCallId":"a","status":"in_progress"});
    assert!(matches!(
        tools.progress(&running, Event::Activity("tool")),
        Event::Tool("task_list")
    ));
    for id in ["a", "b", "c"] {
        let done = json!({"sessionUpdate":"tool_call_update","toolCallId":id,"status":"completed"});
        let e = tools.progress(&done, Event::Activity("tool"));
        if id == "c" {
            assert!(matches!(e, Event::Activity("working")));
        }
    }
    assert!(matches!(
        tools.progress(&running, Event::Activity("tool")),
        Event::Activity("tool")
    ));
    assert!(matches!(
        Event::tool(&json!("secret prompt")),
        Event::Activity("tool")
    ));
}

#[test]
fn passive_compaction_is_not_a_tool() {
    for bridge in [false, true] {
        for kind in ["compaction_update", "compaction_summary_chunk"] {
            let frame = json!({"sessionUpdate":kind,"status":"completed"});
            assert!(update(&frame, bridge, &mut 0).unwrap().is_none());
        }
    }
}
