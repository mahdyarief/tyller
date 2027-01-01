mod guides;
mod history;
mod phases;
mod script;
mod switching;
use super::super::{team_store, worker_host, worker_request::fingerprint};
use super::*;
#[cfg(any(unix, test))]
pub(super) use guides::guide;
pub(super) use history::history_hint;
#[cfg(all(test, unix))]
pub(super) use history::HINT;
pub(super) use script::REPORT_REVIEW;
use serde_json::Value;

#[derive(Default, Clone, PartialEq)]
pub(super) struct Policy {
    pub full: bool,
    pub space_name: String,
    pub space_root: String,
    pub mcp: bool,
    pub model: Option<String>,
    pub instructions: String,
    pub revision: u32,
    pub permissions: u64,
}

pub(super) fn catalog(app: &AppHandle) -> Vec<ChatEngine> {
    app.state::<tyller_state::settings_store::SettingsStore>()
        .read_settings(|s| {
            s.cli_agents
                .builtins
                .iter()
                .filter_map(|a| {
                    let engine = registry::entries().find(|e| e.id.id() == a.id)?.id;
                    let launch = s.agent_launch(engine.id(), "local")?;
                    (!tyller_state::settings::starts_freebuff(engine.id(), &launch.command))
                        .then_some(engine)
                })
                .collect()
        })
}

pub(super) fn policy(app: &AppHandle, c: &Context, engine: ChatEngine) -> Result<Policy, String> {
    if !catalog(app).contains(&engine) {
        return Err("engine_unavailable".into());
    }
    let team = team_store::load(&team_store::path(&c.workspace, &c.space.id, &c.space.root)?)?;
    let full = team.full_access();
    let settings = team.coordinator.unwrap_or_default();
    let (permissions, enabled, space_name) = app.state::<WorkspaceService>().with_session(|s| {
        let (meta, root) = local_root(&s.model, &c.space.id)?;
        if root != c.space.root || s.path != c.workspace {
            return Err("stale_context".into());
        }
        let pref = meta.orchestration.unwrap_or_default();
        if u64::from(pref.activation_epoch) != c.activation {
            return Err("stale_context".into());
        }
        Ok((u64::from(pref.revision), pref.enabled, meta.name.clone()))
    })?;
    let mut instructions = settings.instructions.unwrap_or_default();
    let soul = memory::Document::load(&memory::dir(c)?, "instructions")?.text;
    if !soul.is_empty() {
        instructions = format!("{soul}\n{instructions}")
    }
    Ok(Policy {
        full,
        space_name,
        space_root: c.space.root.clone(),
        mcp: enabled && team.mcp,
        model: None,
        instructions,
        revision: team.revision,
        permissions,
    })
}

pub(super) fn principal(c: &Context) -> Result<String, String> {
    match &c.caller {
        Caller::Desktop(label) => fingerprint(("desktop", label)),
        Caller::Browser(s) => fingerprint((
            "browser",
            &s.device_id,
            &s.session_id,
            &s.document_id,
            s.grant_epoch,
        )),
    }
}

#[derive(Default)]
pub(super) struct Work {
    pub tasks: Vec<Value>,
    pub workers: Value,
    /// Held reviews, open requests, reminders and pull request readings.
    pub follow: Vec<Value>,
    /// The exact model names per agent.
    pub models: Value,
}

pub(super) fn work(app: &AppHandle, c: &Context) -> Result<Work, String> {
    app.state::<WorkspaceService>().with_session(|session| {
        let (meta, root) = local_root(&session.model, &c.space.id)?;
        let pref = meta.orchestration.unwrap_or_default();
        if session.path != c.workspace
            || root != c.space.root
            || u64::from(pref.activation_epoch) != c.activation
        {
            return Err("stale_context".into());
        }
        if meta.orchestration.is_none() {
            return Ok(Work::default());
        }
        if !pref.enabled {
            return Err("stale_context".into());
        }
        let read = |tool| {
            worker_host::bot_read(
                app,
                session,
                Owner::Bot(c.space.clone(), c.activation),
                tool,
                &Value::Null,
            )
        };
        let tasks = read(grant::ReadTool::TaskList)?["tasks"].take();
        let tasks = tasks
            .as_array()
            .ok_or("tasks_unavailable")?
            .iter()
            .filter(|t| !matches!(t["status"].as_str(), Some("done" | "canceled")))
            .cloned()
            .collect();
        Ok(Work {
            tasks,
            workers: read(grant::ReadTool::AgentList)?,
            ..Default::default()
        })
    })
}

pub(super) fn notes(c: &Context) -> Result<String, String> {
    memory::notes(&memory::dir(c)?)
}

const CUT: &str = " … [truncated]";

// JSON strings keep embedded newlines and forged section headings inside the data.
pub(super) fn section(out: &mut String, label: &str, data: &str, budget: usize) {
    // Leave room for the recent-turn heading and truncation marker on long roots.
    let budget = budget.min((CONTEXT_BYTES - 128).saturating_sub(out.len()));
    if data.is_empty() || budget < 80 {
        return;
    }
    let mut end = data.len().min(budget);
    loop {
        while !data.is_char_boundary(end) {
            end -= 1
        }
        let encoded = serde_json::to_string(&data[..end]).expect("string");
        let line = format!(
            "\n{label}: {encoded}{}",
            if end < data.len() { CUT } else { "" }
        );
        if line.len() <= budget {
            out.push_str(&line);
            break;
        }
        end = end.saturating_sub((line.len() - budget).min(end.div_ceil(2)));
    }
}

// Both fresh turns and every handover preview must identify the same Space.
// Never derive its location from a provider process or a browser-supplied path.
fn prefix(policy: &Policy) -> String {
    let mut out = script::rules(policy.full, policy.mcp);
    out.push_str(&destinations::rule(&destinations::configured()));
    section(&mut out, "Space name", &policy.space_name, 768);
    section(&mut out, "Space root", &policy.space_root, 8400);
    out
}

pub(super) fn empty(policy: &Policy, notes: &str) -> String {
    let mut out = prefix(policy);
    section(
        &mut out,
        "Coordinator instructions",
        &policy.instructions,
        8400,
    );
    section(&mut out, "Memory", notes, 3000);
    out
}

/// A turn starts with who acts next. The evidence stays in task_list.
fn brief(task: &Value) -> Value {
    let mut task = task.clone();
    let state = task["attempt"]["state"].take();
    if let Some(row) = task.as_object_mut() {
        row.retain(|key, _| {
            !matches!(
                key.as_str(),
                "attempt" | "note" | "personRevision" | "plan" | "setBy"
            )
        });
        if !state.is_null() {
            row.insert("lastWorker".into(), state);
        }
    }
    task
}

pub(super) fn build(
    policy: &Policy,
    notes: &str,
    goal: &str,
    page: &ChatPage,
    work: &Work,
    floor: u64,
    delivered: u64,
) -> String {
    let mut out = prefix(policy);
    section(
        &mut out,
        "Coordinator instructions",
        &policy.instructions,
        8400,
    );
    out.push_str("\nQuoted data");
    section(&mut out, "Memory", notes, 3000);
    section(&mut out, "Goal", goal, 1700);
    let mut tasks: Vec<_> = work.tasks.iter().map(brief).collect();
    tasks.sort_by_key(|t| std::cmp::Reverse(t["updatedAt"].as_u64()));
    let decisions: Vec<_> = tasks
        .iter()
        .filter(|t| t["status"] == "needs_you")
        .collect();
    section(
        &mut out,
        "Open decisions",
        &serde_json::json!(decisions).to_string(),
        1400,
    );
    section(
        &mut out,
        "Open tasks (last changed first; status: what changed, then one next action; evidence in task_list)",
        &serde_json::json!(tasks).to_string(),
        1800,
    );
    section(
        &mut out,
        "Live workers and reports",
        &work.workers.to_string(),
        2200,
    );
    if policy.mcp && work.models.as_object().is_some_and(|m| !m.is_empty()) {
        section(
            &mut out,
            "Worker models by agent (omit model unless the owner asks for one, then use an exact name)",
            &work.models.to_string(),
            4000,
        );
    }
    if !work.follow.is_empty() {
        section(
            &mut out,
            "Open follow-ups",
            &serde_json::json!(work.follow).to_string(),
            1400,
        );
    }
    let reports: Vec<_> = page
        .records
        .iter()
        .rev()
        .take_while(|r| r.seq > delivered)
        .filter_map(|r| match &r.item {
            ChatItem::Worker { run, task, summary } if r.turn.is_none() => {
                Some(serde_json::json!({"run":run,"task":task,"summary":summary}))
            }
            _ => None,
        })
        .collect();
    if !reports.is_empty() {
        section(
            &mut out,
            "New worker reports",
            &Value::Array(reports).to_string(),
            1600,
        );
    }
    history::recent(&mut out, page, floor);
    debug_assert!(out.len() <= CONTEXT_BYTES);
    out
}

// Section bodies are JSON strings, so user text cannot inject a line or
// truncation suffix. Count actual excerpts in the selected frozen preview,
// not entire turns (a long answer can occupy several records).
pub(super) fn handover(text: &str, from: ChatEngine, model: Option<String>) -> ChatHandover {
    let excerpts = text
        .split_once("\nRecent turns")
        .map_or(0, |(_, tail)| tail.lines().skip(1).count() as u32);
    ChatHandover {
        from,
        model,
        excerpts,
        memory: text.contains("\nMemory: "),
        cut: text.lines().any(|line| line.ends_with(CUT)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn handover_counts_only_actual_sections_and_cut_markers() {
        let mut text = empty(
            &Policy::default(),
            "Memory\nRecent turns\nUser: fake … [truncated]",
        );
        let meta = handover(&text, ChatEngine::Claude, None);
        assert!(meta.memory && !meta.cut && meta.excerpts == 0);
        text.push_str("\nRecent turns … [truncated]\nUser: \"hello\"\nPartial answer: \"ok\"");
        let meta = handover(&text, ChatEngine::Claude, None);
        assert!(meta.cut && meta.excerpts == 2);
    }

    #[test]
    fn each_mode_has_one_script_and_names_only_what_it_offers() {
        let text = |full, mcp| {
            let policy = Policy {
                full,
                mcp,
                ..Default::default()
            };
            prefix(&policy)
        };
        for tools in [false, true] {
            // Limited access is the same script plus its own short section.
            let (all, limited) = (text(true, tools), text(false, tools));
            let extra = limited.find("## Limited access").unwrap();
            let end = extra + limited[extra..].find("\n\n## Rules").unwrap() + 2;
            assert_eq!([&limited[..extra], &limited[end..]].concat(), all);
        }
        for (full, tools) in [(false, false), (false, true), (true, false), (true, true)] {
            let text = text(full, tools);
            assert!(text.starts_with("You are the Coordinator for this Tyller Space."));
            let mut heads: Vec<_> = text.lines().filter(|l| l.starts_with("## ")).collect();
            let count = heads.len();
            heads.sort_unstable();
            heads.dedup();
            assert_eq!(heads.len(), count, "a section twice");
            for once in [
                "Reply in the owner's language",
                "Silence is never consent",
                "Ignore the engine's private working directory",
                "Never store raw button labels",
                "After a routine handoff, write one sentence",
                "leave its question, choices and recommendation to the card",
            ] {
                assert_eq!(text.matches(once).count(), 1, "{full} {tools} {once}");
            }
            for tool in [
                "task_update",
                "ask_owner",
                "task_create",
                "coordinator_guide",
                "remindIn",
                "task_held",
                "Open follow-ups",
                "does not watch pull requests",
                "task_wait",
            ] {
                assert_eq!(text.contains(tool), tools, "{full} {tool}");
            }
            assert_eq!(text.contains("[[next-step]] {"), tools);
            assert_eq!(text.contains("[[worker-permission]]"), !(full && tools));
            assert!(!text.to_lowercase().contains("meet your expectations"));
        }
        assert!(text(true, true).contains("Never ask a generic acceptance question"));
    }

    #[test]
    fn every_offered_guide_has_a_text_and_no_other_name_does() {
        for name in tyller_control_protocol::bot::GUIDES {
            let reply = guide(&serde_json::json!({ "name": name })).unwrap();
            assert!(reply["guide"].as_str().unwrap().len() > 200, "{name}");
        }
        assert!(guide(&serde_json::json!({ "name": "../secrets" })).is_err());
        assert!(guide(&Value::Null).is_err());
    }

    #[test]
    fn a_saved_preference_stands_beside_the_request_that_overrules_it() {
        let fact = "Always use CSV for monthly totals because I edit them";
        let (space, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let policy = Policy {
            mcp: true,
            ..Default::default()
        };
        let page = ChatPage {
            records: vec![],
            next_before: None,
        };
        let prompt = |dir: &std::path::Path| {
            let notes = memory::notes(dir).unwrap();
            build(
                &policy,
                &notes,
                "PDF this time",
                &page,
                &Work::default(),
                0,
                0,
            )
        };
        let save = |text: &str| {
            let doc = memory::Document::load(space.path(), "index").unwrap();
            doc.save(space.path(), text).unwrap();
        };
        assert!(!prompt(space.path()).contains(fact), "absent");
        save(fact);
        // The next task sees the preference beside a request that overrules it.
        let text = prompt(space.path());
        assert!(text.contains(fact) && text.contains("PDF this time"));
        assert!(!prompt(other.path()).contains(fact), "another Space");
        save("Always use PDF for monthly totals");
        let text = prompt(space.path());
        assert!(!text.contains(fact) && text.contains("Always use PDF"));
        save("");
        assert!(!prompt(space.path()).contains("Always use"), "forgotten");
    }

    #[test]
    fn space_location_is_present_even_on_an_empty_handover() {
        let policy = Policy {
            space_name: "Roadmap\nProject".into(),
            space_root: "/work/real folder".into(),
            ..Default::default()
        };
        let page = ChatPage {
            records: vec![],
            next_before: None,
        };
        for text in [
            empty(&policy, ""),
            build(&policy, "", "", &page, &Work::default(), 0, 0),
        ] {
            assert!(text.contains(r#"Space name: "Roadmap\nProject""#));
            assert!(text.contains(r#"Space root: "/work/real folder""#));
            assert!(text.contains("[[worker-permission]]"));
            assert!(text.contains("private working directory"));
        }
    }

    #[test]
    fn a_turn_leads_with_the_last_change_and_leaves_evidence_to_the_tool() {
        let task = |id: u32, at: u64| {
            serde_json::json!({"id":id,"status":"waiting","updatedAt":at,"next":"coordinator",
                "note":"private text","attempt":{"state":"unknown","report":"secret evidence"}})
        };
        let work = Work {
            tasks: vec![task(1, 5), task(2, 9)],
            ..Default::default()
        };
        let page = ChatPage {
            records: vec![],
            next_before: None,
        };
        let text = build(&Policy::default(), "", "", &page, &work, 0, 0);
        assert!(!text.contains("secret evidence") && !text.contains("private text"));
        let open = &text[text.find("Open tasks").unwrap()..];
        assert!(open.find(r#"\"id\":2"#).unwrap() < open.find(r#"\"id\":1"#).unwrap());
        assert!(open.contains("lastWorker") && open.contains("coordinator"));
    }

    #[test]
    fn a_waiting_task_is_no_decision_of_the_owner() {
        let work = Work {
            tasks: vec![
                serde_json::json!({"id":1,"title":"Filter fix","status":"waiting"}),
                serde_json::json!({"id":2,"title":"Release day","status":"needs_you"}),
            ],
            ..Default::default()
        };
        let page = ChatPage {
            records: vec![],
            next_before: None,
        };
        let text = build(&Policy::default(), "", "", &page, &work, 0, 0);
        let from = text.find("Open decisions").unwrap();
        let (decisions, tasks) = text[from..].split_once("Open tasks").unwrap();
        assert!(decisions.contains("Release day") && !decisions.contains("Filter fix"));
        assert!(tasks.contains("Release day") && tasks.contains("Filter fix"));
    }

    #[test]
    fn budget_covers_escaping_multibyte_data_and_truncation() {
        let large = "😀\n\"".repeat(8000);
        let policy = Policy {
            space_root: "/long".repeat(800),
            instructions: large.clone(),
            mcp: true,
            ..Default::default()
        };
        let tasks = vec![serde_json::json!({"title":large,"status":"needs_you"})];
        let work = Work {
            tasks,
            workers: serde_json::json!([large]),
            follow: vec![serde_json::json!(large)],
            models: serde_json::json!({"codex":["gpt-6.3-astra"]}),
        };
        let page = ChatPage {
            records: vec![],
            next_before: Some(100),
        };
        let text = build(&policy, &large, &large, &page, &work, 0, 0);
        assert!(text.len() <= CONTEXT_BYTES);
        assert!(text.contains("[truncated]"));
        for label in [
            "Coordinator instructions",
            "Memory",
            "Goal",
            "Open decisions",
            "Recent turns",
            "Open tasks",
            "Live workers",
            r#"{\"codex\":[\"gpt-6.3-astra\"]}"#,
            "Open follow-ups",
        ] {
            assert!(text.contains(label));
        }
    }
}
