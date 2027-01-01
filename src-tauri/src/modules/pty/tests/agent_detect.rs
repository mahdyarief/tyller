use super::*;
use tyller_pty_core::agent_detect::{
    MAX_NOTIFY_BODY, NOTIFY_BURST, NOTIFY_DUPLICATE, NOTIFY_WINDOW,
};

fn run_all(d: &mut AgentDetector, input: &[u8]) -> Vec<Signal> {
    let mut out = Vec::new();
    d.process(input, |signal| out.push(signal));
    out
}

fn run(d: &mut AgentDetector, input: &[u8]) -> Vec<Transition> {
    run_all(d, input)
        .into_iter()
        .filter_map(|signal| match signal {
            Signal::Transition(transition) => Some(transition),
            Signal::Notification(_) => None,
            Signal::Prompt | Signal::Cwd(_) | Signal::UnnamedCommand(_) => None,
        })
        .collect()
}

fn notifications(d: &mut AgentDetector, input: &[u8]) -> Vec<TerminalNotification> {
    run_all(d, input)
        .into_iter()
        .filter_map(|signal| match signal {
            Signal::Notification(notification) => Some(notification),
            Signal::Transition(_) => None,
            Signal::Prompt | Signal::Cwd(_) | Signal::UnnamedCommand(_) => None,
        })
        .collect()
}

fn osc(body: &str) -> Vec<u8> {
    let mut v = vec![ESC, OSC_INTRO];
    v.extend_from_slice(body.as_bytes());
    v.extend_from_slice(&[ESC, ST_FINAL]);
    v
}

fn started(agent: &str) -> Transition {
    Transition::Started {
        agent: agent.into(),
    }
}

#[test]
fn arms_on_agent_command() {
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, &osc("133;C;claude -p hello")),
        vec![started("claude")]
    );
}

#[test]
fn arms_on_the_command_of_every_built_in_agent() {
    // With no settings read, as in the terminal host.
    let defaults = tyller_pty_core::agent_detect::default_agents();
    for agent in tyller_state::settings::builtin_agents() {
        for command in [
            agent.command.clone(),
            format!("/opt/bin/{} --x", agent.command),
        ] {
            assert_eq!(
                command_agent(&command, &defaults),
                Some(agent.id.clone()),
                "{command}"
            );
            let mut d = AgentDetector::new();
            assert_eq!(
                run(&mut d, &osc(&format!("133;C;{command}"))),
                vec![started(&agent.id)],
                "{command}"
            );
        }
    }
    // The editor of the same name, and another program.
    for other in ["antigravity .", "agyx"] {
        assert_eq!(command_agent(other, &defaults), None);
    }
}

#[test]
fn arms_on_pathed_and_wrapped_command() {
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, &osc("133;C;/usr/local/bin/codex exec")),
        vec![started("codex")]
    );
    let mut d2 = AgentDetector::new();
    assert_eq!(
        run(&mut d2, &osc("133;C;npx claude")),
        vec![started("claude")]
    );
}

#[test]
fn arms_on_dash_suffixed_alias() {
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, &osc("133;C;claude-enigma")),
        vec![started("claude")]
    );
}

#[test]
fn does_not_arm_on_other_commands() {
    let mut d = AgentDetector::new();
    assert!(run(&mut d, &osc("133;C;vim src/main.rs")).is_empty());
    assert!(run(&mut d, &osc("133;C;cat claude.txt")).is_empty());
    assert!(run(&mut d, &osc("133;C;claudexyz")).is_empty());
}

#[test]
fn ignores_bell_and_plain_output() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;claude"));
    assert!(run(&mut d, &[BEL]).is_empty());
    assert!(run(&mut d, b"thinking...\x07more").is_empty());
}

#[test]
fn tyller_marker_drives_status() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;claude"));
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;attention")),
        vec![Transition::Attention]
    );
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;working")),
        vec![Transition::Working]
    );
    assert!(run(&mut d, &osc("777;notify;Terax;working")).is_empty());
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;finished")),
        vec![Transition::Finished]
    );
}

#[test]
fn tyller_marker_auto_arms_without_preexec() {
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;attention")),
        vec![started("claude"), Transition::Attention]
    );
}

#[test]
fn four_field_marker_self_arms_named_agent() {
    // Fresh arm already implies Working, so `working` emits only Started.
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;codex;working")),
        vec![started("codex")]
    );
    let mut g = AgentDetector::new();
    assert_eq!(
        run(&mut g, &osc("777;notify;Terax;gemini;finished")),
        vec![started("gemini"), Transition::Finished]
    );
}

#[test]
fn pi_marker_self_arms_and_drives_status() {
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;pi;working")),
        vec![started("pi")]
    );
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;pi;finished")),
        vec![Transition::Finished]
    );
}

#[test]
fn four_field_marker_ignores_unknown_agent() {
    let mut d = AgentDetector::new();
    assert!(run(&mut d, &osc("777;notify;Terax;evil;attention")).is_empty());
    // A known agent in the same chunk still works.
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;codex;attention")),
        vec![started("codex"), Transition::Attention]
    );
}

#[test]
fn four_field_marker_drives_status_after_preexec() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;gemini"));
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;gemini;attention")),
        vec![Transition::Attention]
    );
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;gemini;working")),
        vec![Transition::Working]
    );
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;gemini;finished")),
        vec![Transition::Finished]
    );
}

thread_local! {
    static NOW: std::cell::Cell<Option<Instant>> = const { std::cell::Cell::new(None) };
}

fn fake_now() -> Instant {
    NOW.with(|now| {
        let value = now.get().unwrap_or_else(Instant::now);
        now.set(Some(value));
        value
    })
}

fn advance(by: Duration) {
    NOW.with(|now| now.set(Some(fake_now() + by)));
}

fn timed() -> AgentDetector {
    AgentDetector::with_clock(AgentLink::new(), fake_now)
}

#[test]
fn generic_osc777_and_osc9_attention_only_when_armed() {
    let mut d = timed();
    assert!(run(&mut d, &osc("777;notify;Other;ready")).is_empty());
    assert!(run(&mut d, &osc("9;needs you")).is_empty());
    run(&mut d, &osc("133;C;codex"));
    assert_eq!(
        run(&mut d, &osc("777;notify;Codex;ready")),
        vec![Transition::Attention]
    );
    advance(ATTENTION_REPEAT);
    assert_eq!(
        run(&mut d, &osc("9;needs you")),
        vec![Transition::Attention]
    );
    assert!(run(&mut d, &osc("9;4;1;50")).is_empty());
}

#[test]
fn repeated_generic_attention_is_one_transition_until_the_window_passes() {
    let mut d = timed();
    run(&mut d, &osc("133;C;codex"));
    assert_eq!(
        run(&mut d, &osc("9;turn complete")),
        vec![Transition::Attention]
    );
    // A TUI that rings OSC 9 on every redraw must not flood the frontend.
    for _ in 0..500 {
        advance(Duration::from_millis(5));
        assert!(run(&mut d, &osc("9;still waiting")).is_empty());
    }
    // The next turn of an agent without hooks arrives much later.
    advance(ATTENTION_REPEAT);
    assert_eq!(
        run(&mut d, &osc("9;turn complete")),
        vec![Transition::Attention]
    );
}

#[test]
fn a_new_turn_after_working_is_a_fresh_transition() {
    let mut d = timed();
    run(&mut d, &osc("133;C;claude"));
    assert_eq!(run(&mut d, &osc("9;done")), vec![Transition::Attention]);
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;working")),
        vec![Transition::Working]
    );
    assert_eq!(
        run(&mut d, &osc("9;done again")),
        vec![Transition::Attention]
    );
}

#[test]
fn a_hook_marker_and_its_generic_twin_are_one_attention() {
    let mut d = timed();
    run(&mut d, &osc("133;C;codex"));
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;codex;finished")),
        vec![Transition::Finished]
    );
    assert!(run(&mut d, &osc("9;Agent turn complete")).is_empty());
    advance(ATTENTION_REPEAT);
    assert_eq!(
        run(&mut d, &osc("9;Agent turn complete")),
        vec![Transition::Attention]
    );
}

#[test]
fn disarming_forgets_the_attention_window() {
    let mut d = timed();
    run(&mut d, &osc("133;C;codex"));
    assert_eq!(run(&mut d, &osc("9;x")), vec![Transition::Attention]);
    run(&mut d, &osc("133;D;0"));
    run(&mut d, &osc("133;C;codex"));
    assert_eq!(run(&mut d, &osc("9;x")), vec![Transition::Attention]);
}

#[test]
fn plain_output_is_skipped_without_scanning_state_and_escapes_still_split_anywhere() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;claude"));
    let big = vec![b'a'; 1024 * 1024];
    assert!(run(&mut d, &big).is_empty());
    let marker = osc("777;notify;Terax;attention");
    // Every split point of the marker, embedded in plain text.
    for split in 1..marker.len() {
        let mut d = AgentDetector::new();
        run(&mut d, &osc("133;C;claude"));
        let mut out = run(&mut d, &[&big[..100], &marker[..split]].concat());
        out.extend(run(&mut d, &[&marker[split..], &big[..100]].concat()));
        assert_eq!(out, vec![Transition::Attention], "split at {split}");
    }
}

#[test]
fn a_body_that_ends_exactly_at_the_limit_still_terminates() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;claude"));
    let body = format!("9;{}", "x".repeat(OSC_MAX - 2));
    assert_eq!(body.len(), OSC_MAX);
    assert_eq!(run(&mut d, &osc(&body)), vec![Transition::Attention]);
    let too_long = format!("9;{}", "x".repeat(OSC_MAX - 1));
    assert!(run(&mut d, &osc(&too_long)).is_empty());
    // The decoder resynchronises on the next sequence.
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;attention")),
        vec![Transition::Attention]
    );
}

#[test]
fn exits_on_133d() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;claude"));
    assert_eq!(run(&mut d, &osc("133;D;0")), vec![Transition::Exited]);
    assert!(run(&mut d, &osc("133;D;0")).is_empty());
}

#[test]
fn bel_terminator_inside_osc_is_not_attention() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;claude"));
    let mut seq = vec![ESC, OSC_INTRO];
    seq.extend_from_slice(b"0;set title");
    seq.push(BEL);
    assert!(run(&mut d, &seq).is_empty());
}

#[test]
fn started_split_across_chunks() {
    let mut d = AgentDetector::new();
    assert!(run(&mut d, &[ESC, OSC_INTRO]).is_empty());
    assert!(run(&mut d, b"133;C;cla").is_empty());
    let mut out = run(&mut d, b"ude");
    out.extend(run(&mut d, &[ESC, ST_FINAL]));
    assert_eq!(out, vec![started("claude")]);
}

#[test]
fn finish_reports_exited_when_armed() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;claude"));
    let mut out = Vec::new();
    d.finish(|signal| out.push(signal));
    assert_eq!(out, vec![Signal::Transition(Transition::Exited)]);
    let mut out2 = Vec::new();
    d.finish(|signal| out2.push(signal));
    assert!(out2.is_empty());
}

#[test]
fn oversized_osc_does_not_panic() {
    let mut d = AgentDetector::new();
    run(&mut d, &osc("133;C;claude"));
    let mut seq = vec![ESC, OSC_INTRO];
    seq.extend(std::iter::repeat_n(b'x', OSC_MAX + 100));
    seq.extend_from_slice(&[ESC, ST_FINAL]);
    assert!(run(&mut d, &seq).is_empty());
    assert_eq!(
        run(&mut d, &osc("777;notify;Terax;attention")),
        vec![Transition::Attention]
    );
}

fn note(kind: NotificationKind, title: Option<&str>, body: &str) -> TerminalNotification {
    TerminalNotification {
        kind,
        title: title.map(str::to_string),
        body: body.to_string(),
    }
}

#[test]
fn arms_on_windows_command_forms() {
    for command in [
        "claude.exe",
        "claude.cmd --resume",
        "CLAUDE.EXE",
        ".\\claude.exe",
        "& 'C:\\Users\\me\\.local\\bin\\claude.exe' -p hi",
        "\"C:\\Program Files\\nodejs\\claude.cmd\" --model opus",
        "C:\\Users\\me\\AppData\\Roaming\\npm\\claude.ps1",
        "npx -y @anthropic-ai/claude-code@latest",
        "cmd /c claude",
        "pwsh -NoProfile -Command claude.exe",
    ] {
        let mut d = AgentDetector::new();
        assert_eq!(
            run(&mut d, &osc(&format!("133;C;{command}"))),
            vec![started("claude")],
            "{command}"
        );
    }
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, &osc("133;C;codex.cmd exec")),
        vec![started("codex")]
    );
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, &osc("133;C;gemini.ps1")),
        vec![started("gemini")]
    );
}

#[test]
fn windows_forms_do_not_arm_on_lookalikes() {
    for command in [
        "claude.txt",
        "notepad claude.md",
        "claudexyz.exe",
        "type claude.log",
        "dir C:\\docs\\claude.bak",
    ] {
        let mut d = AgentDetector::new();
        assert!(
            run(&mut d, &osc(&format!("133;C;{command}"))).is_empty(),
            "{command}"
        );
    }
}

#[test]
fn a_bell_is_a_terminal_notification() {
    let mut d = timed();
    assert_eq!(
        notifications(&mut d, b"build done\x07"),
        vec![note(NotificationKind::Bell, None, "")]
    );
}

#[test]
fn an_armed_agents_bell_is_not_a_terminal_notification() {
    let mut d = timed();
    run(&mut d, &osc("133;C;opencode"));
    assert!(run_all(&mut d, b"ding\x07").is_empty());
    run(&mut d, &osc("133;D;0"));
    advance(NOTIFY_WINDOW);
    assert_eq!(notifications(&mut d, b"\x07").len(), 1);
}

#[test]
fn a_bell_terminating_an_osc_is_not_a_bell() {
    let mut d = timed();
    assert!(run_all(&mut d, b"\x1b]0;title\x07").is_empty());
}

#[test]
fn notifications_are_rate_limited_and_deduplicated() {
    let mut d = timed();
    assert_eq!(notifications(&mut d, b"\x07\x07\x07").len(), 1);
    advance(NOTIFY_DUPLICATE);
    assert_eq!(notifications(&mut d, b"\x07").len(), 1);
    // A burst of distinct notifications is capped per window.
    let mut allowed = 0;
    for index in 0..6 {
        advance(NOTIFY_DUPLICATE);
        allowed += notifications(&mut d, &osc(&format!("9;message {index}"))).len();
    }
    assert_eq!(allowed, usize::from(NOTIFY_BURST) - 2);
    advance(NOTIFY_WINDOW);
    assert_eq!(notifications(&mut d, &osc("9;fresh window")).len(), 1);
}

#[test]
fn osc9_is_a_notification_unless_it_is_a_conemu_command() {
    let mut d = timed();
    assert_eq!(
        notifications(&mut d, &osc("9;Build finished")),
        vec![note(NotificationKind::Osc9, None, "Build finished")]
    );
    advance(NOTIFY_DUPLICATE);
    assert_eq!(
        notifications(&mut d, &osc("9;3 tests passed")),
        vec![note(NotificationKind::Osc9, None, "3 tests passed")]
    );
    for command in ["9;4;1;50", "9;4", "9;9;C:\\work", "9;1;100"] {
        advance(NOTIFY_DUPLICATE);
        assert!(notifications(&mut d, &osc(command)).is_empty(), "{command}");
    }
    assert!(notifications(&mut d, &osc("9;")).is_empty());
}

#[test]
fn osc777_notify_splits_title_and_body() {
    let mut d = timed();
    assert_eq!(
        notifications(&mut d, &osc("777;notify;Deploy;prod; 2 of 3 done")),
        vec![note(
            NotificationKind::Osc777,
            Some("Deploy"),
            "prod; 2 of 3 done"
        )]
    );
    advance(NOTIFY_DUPLICATE);
    assert!(notifications(&mut d, &osc("777;precmd")).is_empty());
    assert!(notifications(&mut d, &osc("777;notify;Terax;codex;finished")).is_empty());
}

#[test]
fn osc99_supports_single_chunked_and_base64_notifications() {
    let mut d = timed();
    assert_eq!(
        notifications(&mut d, &osc("99;;Hello")),
        vec![note(NotificationKind::Osc99, None, "Hello")]
    );
    advance(NOTIFY_DUPLICATE);
    let mut chunked = run_all(&mut d, &osc("99;i=1:d=0;Build"));
    chunked.extend(run_all(&mut d, &osc("99;i=1:d=0:p=body;all green")));
    assert!(chunked.is_empty());
    assert_eq!(
        notifications(&mut d, &osc("99;i=1:p=body;!")),
        vec![note(NotificationKind::Osc99, Some("Build"), "all green!")]
    );
    advance(NOTIFY_DUPLICATE);
    assert_eq!(
        notifications(&mut d, &osc("99;e=1;SGVsbG8gd29ybGQ=")),
        vec![note(NotificationKind::Osc99, None, "Hello world")]
    );
    advance(NOTIFY_DUPLICATE);
    for ignored in ["99;p=close:i=1;", "99;p=?;", "99;e=1;***", "99;p=icon;AAAA"] {
        assert!(notifications(&mut d, &osc(ignored)).is_empty(), "{ignored}");
    }
}

#[test]
fn notification_text_is_sanitized_and_bounded() {
    let mut d = timed();
    let long = "x".repeat(1500);
    let out = notifications(&mut d, &osc(&format!("777;notify;a\x01b;{long}")));
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].title.as_deref(), Some("ab"));
    assert!(out[0].body.len() <= MAX_NOTIFY_BODY + 3);
}

#[test]
fn osc_notifications_are_attention_not_notifications_while_an_agent_runs() {
    let mut d = timed();
    run(&mut d, &osc("133;C;codex"));
    let signals = run_all(&mut d, &osc("9;needs you"));
    assert_eq!(signals, vec![Signal::Transition(Transition::Attention)]);
}

#[test]
fn notification_event_wire_shape() {
    let event = note(NotificationKind::Osc777, Some("T"), "B").into_event(4);
    assert_eq!(
        serde_json::to_value(event).unwrap(),
        serde_json::json!({ "ptyId": 4, "title": "T", "body": "B", "kind": "osc777" })
    );
    let bell = note(NotificationKind::Bell, None, "").into_event(1);
    assert_eq!(
        serde_json::to_value(bell).unwrap(),
        serde_json::json!({ "ptyId": 1, "body": "", "kind": "bell" })
    );
}

fn hooked(link: &Arc<AgentLink>, intent: HookIntent) -> Vec<Transition> {
    link.apply_hook("claude", intent).0
}

#[test]
fn hooks_self_arm_then_track_turns() {
    let link = AgentLink::new();
    assert_eq!(hooked(&link, HookIntent::Start), vec![started("claude")]);
    assert!(hooked(&link, HookIntent::Working).is_empty());
    assert!(hooked(&link, HookIntent::Activity).is_empty());
    assert_eq!(
        hooked(&link, HookIntent::Attention),
        vec![Transition::Attention]
    );
    assert!(hooked(&link, HookIntent::Attention).is_empty());
    assert_eq!(
        hooked(&link, HookIntent::Finished),
        vec![Transition::Finished]
    );
    assert_eq!(
        hooked(&link, HookIntent::Working),
        vec![Transition::Working]
    );
    assert!(hooked(&link, HookIntent::Quiet).is_empty());
}

#[test]
fn tool_activity_never_hides_a_pending_attention() {
    let link = AgentLink::new();
    hooked(&link, HookIntent::Working);
    assert_eq!(
        hooked(&link, HookIntent::Attention),
        vec![Transition::Attention]
    );
    // A background tool hook that lost the race against the permission
    // request arrives afterwards, and so does tool traffic for another tool.
    for _ in 0..3 {
        assert!(hooked(&link, HookIntent::Activity).is_empty());
    }
    // Still waiting: another attention is the same moment, not a new one.
    assert!(hooked(&link, HookIntent::Attention).is_empty());
    assert_eq!(
        hooked(&link, HookIntent::Working),
        vec![Transition::Working]
    );
}

#[test]
fn trailing_activity_hooks_do_not_start_an_agent() {
    let link = AgentLink::new();
    assert!(hooked(&link, HookIntent::Activity).is_empty());
    assert!(hooked(&link, HookIntent::Quiet).is_empty());
    assert!(!link.is_armed());
    assert!(!link.is_hooked());
}

#[test]
fn a_first_attention_hook_arms_before_signalling() {
    let link = AgentLink::new();
    assert_eq!(
        hooked(&link, HookIntent::Attention),
        vec![started("claude"), Transition::Attention]
    );
}

#[test]
fn a_hook_after_osc_arming_does_not_start_twice() {
    let link = AgentLink::new();
    let mut d = AgentDetector::with_link(link.clone());
    assert_eq!(run(&mut d, &osc("133;C;claude")), vec![started("claude")]);
    assert!(hooked(&link, HookIntent::Start).is_empty());
    assert!(link.is_hooked());
    assert!(run(&mut d, &osc("133;C;claude")).is_empty());
}

#[test]
fn osc_state_hints_are_ignored_for_a_hooked_agent() {
    let link = AgentLink::new();
    let mut d = timed_with(link.clone());
    run(&mut d, &osc("133;C;codex"));
    hooked(&link, HookIntent::Working);
    assert!(run_all(&mut d, &osc("9;Agent turn complete")).is_empty());
    assert!(run_all(&mut d, &osc("777;notify;Terax;codex;finished")).is_empty());
    assert!(run_all(&mut d, b"\x07").is_empty());
    // Process lifecycle still comes from OSC 133.
    assert_eq!(run(&mut d, &osc("133;D;0")), vec![Transition::Exited]);
    assert!(!link.is_hooked());
    run(&mut d, &osc("133;C;codex"));
    advance(ATTENTION_REPEAT);
    assert_eq!(run(&mut d, &osc("9;done")), vec![Transition::Attention]);
}

#[test]
fn a_hook_after_the_process_exited_starts_a_fresh_run() {
    let link = AgentLink::new();
    let mut d = AgentDetector::with_link(link.clone());
    run(&mut d, &osc("133;C;claude"));
    run(&mut d, &osc("133;D;0"));
    assert_eq!(hooked(&link, HookIntent::Working), vec![started("claude")]);
}

fn timed_with(link: Arc<AgentLink>) -> AgentDetector {
    AgentDetector::with_clock(link, fake_now)
}

fn cwds(d: &mut AgentDetector, input: &[u8]) -> Vec<String> {
    run_all(d, input)
        .into_iter()
        .filter_map(|signal| match signal {
            Signal::Cwd(cwd) => Some(cwd),
            _ => None,
        })
        .collect()
}

// The same inputs as the desktop page's osc-handlers.test.ts.
#[test]
fn osc7_is_read_as_the_desktop_page_reads_it() {
    for (uri, expected) in [
        ("file:///c/Users/leo/project", Some("C:/Users/leo/project")),
        ("file:///C:/Users/me/project", Some("C:/Users/me/project")),
        ("file://host/home/me/a%20b", Some("/home/me/a b")),
        ("file://BOX/C:\\Users\\me\\proj", Some("C:/Users/me/proj")),
        (
            "file:///D:\\My Docs\\100% real #1",
            Some("D:/My Docs/100% real #1"),
        ),
        (
            "file://BOX/C:\\Users\\a%20b\\c%2Fd",
            Some("C:/Users/a%20b/c%2Fd"),
        ),
        ("file://BOX/C:\\", Some("C:/")),
        (
            "file://BOX/\\\\server\\share\\dir",
            Some("//server/share/dir"),
        ),
        ("file:///C:/Users/a%20b", Some("C:/Users/a b")),
        ("https://example.com/path", None),
        ("/bare", None),
        ("file://host", None),
        ("", None),
    ] {
        assert_eq!(
            osc7_cwd(uri.as_bytes(), None, true).as_deref(),
            expected,
            "{uri}"
        );
    }
    assert_eq!(
        osc7_cwd(b"file:///c/x", None, false).as_deref(),
        Some("/c/x")
    );
    // Not UTF-8 once decoded: kept as sent, as decodeURIComponent failing does.
    assert_eq!(
        osc7_cwd(b"file:///a%FF", None, false).as_deref(),
        Some("/a%FF")
    );
}

#[test]
fn osc7_from_another_machine_or_with_control_characters_is_refused() {
    let read = |uri: &str| osc7_cwd(uri.as_bytes(), Some("Box"), false);
    for local in [
        "file:///w",
        "file://localhost/w",
        "file://box/w",
        "file://Box/w",
    ] {
        assert_eq!(read(local).as_deref(), Some("/w"), "{local}");
    }
    for refused in [
        "file://server/w",
        "file://box.example/w",
        "file:///w%0Ax",
        "file:///w%1B[2J",
        "file:///w%00",
        "file:///w\u{9b}x",
    ] {
        assert_eq!(read(refused), None, "{refused}");
    }
}

#[test]
fn only_a_prompt_moves_the_folder() {
    let mut d = AgentDetector::new();
    assert_eq!(cwds(&mut d, &osc("7;file:///home/me")), ["/home/me"]);
    assert!(cwds(
        &mut d,
        &[osc("133;A"), osc("133;B"), osc("7;file:///typed")].concat()
    )
    .is_empty());
    assert!(cwds(
        &mut d,
        &[osc("133;C;cat x"), osc("7;file:///printed")].concat()
    )
    .is_empty());
    assert_eq!(
        cwds(&mut d, &[osc("133;D;0"), osc("7;file:///next")].concat()),
        ["/next"]
    );
    // Split over reads, and too long to be a report.
    let split = osc("7;file:///split");
    assert!(cwds(&mut d, &split[..9]).is_empty());
    assert_eq!(cwds(&mut d, &split[9..]), ["/split"]);
    assert!(cwds(&mut d, &osc(&format!("7;file:///{}", "a".repeat(OSC_MAX)))).is_empty());
}

#[test]
fn a_command_without_a_name_is_handed_on_and_armed_only_while_it_runs() {
    let mut d = AgentDetector::new();
    let mut named = AgentDetector::new();
    let link = d.link.clone();
    let mut seen = Vec::new();
    let mut feed = |d: &mut AgentDetector, body: &str| {
        d.process(&osc(body), |signal| {
            if let Signal::UnnamedCommand(command) = signal {
                seen.push(command);
            }
        });
        seen.last().copied()
    };
    assert_eq!(
        feed(&mut named, "133;C;codex"),
        None,
        "an agent named by the line needs no look"
    );
    assert!(
        feed(&mut d, "133;C;ls").is_some(),
        "a command without an agent is handed on"
    );
    feed(&mut d, "133;D;0");
    let first = feed(&mut d, "133;C").unwrap();
    assert!(link.is_current_command(first));
    feed(&mut d, "133;D;0");
    assert!(!link.arm_command(first), "it ended before the look");
    let second = feed(&mut d, "133;C").unwrap();
    assert!(link.arm_command(second));
    assert!(!link.arm_command(second), "armed once");
    assert_eq!(run(&mut d, &osc("133;D;0")), vec![Transition::Exited]);
}

#[test]
fn freebuff_is_quiet_only_after_a_long_silence_and_a_redraw_does_not_end_it() {
    let link = AgentLink::default();
    assert_eq!(link.watch_freebuff(1_000), None, "nothing runs yet");
    assert!(link.arm());
    let run = link.watch_freebuff(1_000).unwrap();
    assert_eq!(link.last_output(), None);
    assert_eq!(
        link.look_for_quiet(run, 1_000),
        Silence::Wait(QUIET_AFTER_MS)
    );

    // A spinner keeps it running, whatever it draws.
    for at in (2_000..90_000).step_by(100) {
        assert!(!link.note_output(at));
    }
    assert_eq!(
        link.look_for_quiet(run, 90_000),
        Silence::Wait(QUIET_AFTER_MS - 100)
    );
    assert_eq!(link.quiet_since(), None);
    assert_eq!(link.look_for_quiet(run, 149_900), Silence::Quiet(89_900));
    assert_eq!(link.quiet_since(), Some(89_900));

    // One redraw, or one every minute, is no work.
    for at in [200_000, 200_050, 260_000, 320_000] {
        assert!(!link.note_output(at), "{at}");
    }
    assert_eq!(
        (link.last_output(), link.quiet_since()),
        (Some(320_000), Some(89_900))
    );

    // Output that keeps coming is told once.
    let told = (400_000..410_000)
        .step_by(500)
        .filter(|at| link.note_output(*at))
        .count();
    assert_eq!((told, link.quiet_since()), (1, None));
}

#[test]
fn a_quiet_freebuff_that_ended_is_not_looked_at_again() {
    let link = AgentLink::default();
    link.arm();
    let run = link.watch_freebuff(1).unwrap();
    assert!(matches!(
        link.look_for_quiet(run, 100_000),
        Silence::Quiet(1)
    ));
    assert!(link.is_freebuff());
    link.disarm();
    assert!(!link.is_freebuff());
    assert_eq!(link.quiet_since(), None);
    assert_eq!(link.look_for_quiet(run, 200_000), Silence::Ended);
    link.arm();
    assert_eq!(
        link.look_for_quiet(run, 200_000),
        Silence::Ended,
        "another run"
    );
    // Other agents are never called quiet: nothing looks at them.
    assert!(!link.is_freebuff());
}

#[test]
fn a_freebuff_command_is_named_and_its_account_commands_are_not() {
    let mut d = AgentDetector::new();
    assert_eq!(
        run(&mut d, b"\x1b]133;C;freebuff-auth run auto\x07"),
        [Transition::Started {
            agent: "freebuff".into()
        }]
    );
    assert_eq!(run(&mut d, b"spinner \x1b[2K spinner \x07"), []);
    assert_eq!(
        run(&mut d, b"\x1b]9;look here\x07"),
        [Transition::Attention]
    );
    assert_eq!(run(&mut d, b"\x1b]133;D;0\x07"), [Transition::Exited]);
    assert_eq!(run(&mut d, b"\x1b]133;C;freebuff-auth list\x07"), []);
}

#[test]
fn worker_output_wakes_once_even_when_output_races_registration() {
    let state = crate::modules::pty::PtyState::default();
    let changes = state.subscribe_invalidation();
    let initial = *changes.borrow();
    let link = AgentLink::default();
    link.wake_on_output(&state, None);
    link.note_output(1);
    link.note_output(2);
    assert_eq!(*changes.borrow(), initial + 1);
    let observed = link.last_output();
    link.note_output(120_003);
    link.wake_on_output(&state, observed);
    link.note_output(120_004);
    assert_eq!(*changes.borrow(), initial + 2);
}

#[test]
fn progress_is_coalesced_across_reads_and_never_attention() {
    let mut detector = AgentDetector::new();
    assert!(run_all(&mut detector, b"\x1b]9;4;1;4").is_empty());
    assert_eq!(detector.take_progress(), None);
    assert!(run_all(&mut detector, b"2\x07\x1b]9;4;1;50\x1b\\").is_empty());
    assert_eq!(detector.take_progress().as_deref(), Some("4;1;50"));
    assert_eq!(detector.take_progress(), None);
    assert!(run_all(&mut detector, &osc("9;4;2;oops")).is_empty());
    assert_eq!(detector.take_progress(), None);
}
