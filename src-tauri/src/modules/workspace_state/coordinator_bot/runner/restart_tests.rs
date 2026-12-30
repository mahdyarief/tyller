use super::*;
use crate::modules::workspace_state::task_list;

#[test]
fn restart_probe_engine_killed_mid_turn() {
    let f = Fixture::new();
    let turn = f.send(false, "one", "crash");
    f.idle();
    let snapshot = f.snapshot(false);
    assert_eq!(snapshot.state, Some(TurnState::Completed));
    assert_eq!(turn, f.send(false, "one", "crash"));
    assert_eq!(f.starts.load(SeqCst), 2);
    assert_eq!(
        snapshot
            .page
            .records
            .iter()
            .filter(|r| matches!(r.item, ChatItem::User { .. }))
            .count(),
        1
    );
}

#[test]
fn restart_probe_preserve_desktop_queue_for_revalidation() {
    let f = Fixture::new();
    let c = f.context(false);
    let mut writer = journal::open(&c.workspace, &c.space).unwrap();
    let key = TurnKey {
        space: c.space.clone(),
        activation: 1,
        generation: 1,
        turn: "queued".into(),
    };
    writer
        .submit(
            "q",
            journal::Message {
                text: "finish",
                images: &[],
                caller: Some(&c),
            },
            &key,
            "desktop",
            ChatEngine::Codex,
            None,
        )
        .unwrap();
    drop(writer);
    assert_eq!(f.snapshot(false).state, Some(TurnState::Queued));
    f.idle();
    assert_eq!(f.starts.load(SeqCst), 1);
}

fn kill_at_launch(job: &Job) -> bool {
    match std::env::var("TYLLER_TEST_PHASE").as_deref() {
        Ok("before") => job.input == "before",
        Ok("claimed") => job.continuing,
        _ => false,
    }
}

pub(super) fn kill_self() -> ! {
    Command::new("/bin/kill")
        .args(["-9", &std::process::id().to_string()])
        .status()
        .unwrap();
    panic!("SIGKILL not delivered")
}

pub(super) fn child(f: &Fixture, phase: &str) {
    use std::os::unix::process::ExitStatusExt;
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", std::thread::current().name().unwrap()])
        .env("TYLLER_RUNNER_TEST_DIR", f.dir.path())
        .env("TMPDIR", f.dir.path())
        .env("TYLLER_TEST_PHASE", phase);
    let status = cmd.status().unwrap();
    if phase == "term" {
        assert!(status.success());
    } else {
        assert_eq!(status.signal(), Some(9));
    }
}

#[test]
fn restart_probe_runner_boundaries() {
    if let Ok(phase) = std::env::var("TYLLER_TEST_PHASE") {
        let f = Fixture::new();
        if phase == "claimed" {
            f.snapshot(false);
            f.idle();
            panic!("claim did not launch");
        }
        if phase == "before" {
            f.send(false, "first", "before");
            f.idle();
            panic!("engine did not launch");
        }
        f.send(false, "first", "hold");
        f.streaming();
        f.send(true, "second", "finish");
        f.send(false, "third", "finish");
        if phase == "term" {
            let main = gtk::glib::MainLoop::new(None, false);
            let end = main.clone();
            let slot = f.slot.clone();
            on_terminate(move || {
                teardown::drain(&[slot], Duration::from_millis(30));
                end.quit();
            });
            Command::new("/bin/kill")
                .args(["-TERM", &std::process::id().to_string()])
                .status()
                .unwrap();
            main.run();
            f.idle();
            return;
        }
        kill_self()
    }
    for phase in ["before", "after", "term", "revoked", "twice"] {
        let f = Fixture::new();
        child(&f, if phase == "twice" { "before" } else { phase });
        if phase == "twice" {
            child(&f, "claimed");
        }
        f.revoked.store(phase == "revoked", SeqCst);
        let initial = f.snapshot(false);
        f.idle();
        if phase == "twice" {
            assert_eq!(f.starts.load(SeqCst), 0);
            let turn = initial.page.records[0].turn.clone().unwrap();
            f.call(
                false,
                ChatAction::ContinueReply {
                    turn,
                    generation: 1,
                },
            );
            f.idle();
        }
        let snapshot = f.snapshot(false);
        let rows = &snapshot.page.records;
        let users: Vec<_> = rows
            .iter()
            .filter(|r| matches!(r.item, ChatItem::User { .. }))
            .map(|r| r.turn.as_ref().unwrap())
            .collect();
        let actual: Vec<_> = rows
            .iter()
            .filter(|r| {
                matches!(
                    r.item,
                    ChatItem::Turn {
                        state: TurnState::Completed,
                        ..
                    }
                )
            })
            .map(|r| r.turn.as_ref().unwrap())
            .collect();
        if phase == "revoked" {
            assert_eq!(actual, [users[0], users[2]]);
            assert!(rows.iter().any(
                |r| matches!(&r.item,ChatItem::Turn{reason:Some(s),..} if s=="not_delivered")
            ));
        } else {
            assert_eq!(actual, users, "{phase}");
        }
        assert_eq!(f.starts.load(SeqCst), actual.len());
        *f.slot.lock().unwrap() = None;
        f.snapshot(false);
        f.idle();
        assert_eq!(f.starts.load(SeqCst), actual.len());
    }
}

/// The turn is interrupted once the returned writer is dropped.
fn interrupted(f: &Fixture, request: &str, stop: bool) -> (Writer, String) {
    let c = f.context(false);
    let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
    let (ChatReply::Accepted { turn, .. }, _) = w
        .submit(
            f,
            f.context(false),
            ChatAction::SendMessage {
                request: request.into(),
                text: "Review the export".into(),
                generation: 1,
                choice_revision: None,
                images: vec![],
            },
        )
        .unwrap()
    else {
        panic!()
    };
    w.state(&turn, TurnState::Running, None).unwrap();
    if stop {
        w.state(&turn, TurnState::Running, Some("stopping".into()))
            .unwrap();
    } else {
        w.append(
            Some(&turn),
            ChatItem::EffectStarted {
                operation: "task_update task #7".into(),
            },
            Durability::Sync,
        )
        .unwrap();
    }
    (w, turn)
}

#[test]
fn restart_claim_is_scoped_and_includes_open_effects() {
    let f = Fixture::new();
    interrupted(&f, "first", false);
    let c = f.context(false);
    let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
    w.restore_jobs(&*f).unwrap();
    assert_eq!(w.queue.len(), 1);
    let mut job = w.queue.pop_front().unwrap();
    w.prepare(&*f, &mut job).unwrap();
    assert!(job.input.contains("task_update task #7"));
    assert!(job.input.contains("read tools"));
    assert!(!job.input.contains("Review the export"));
    assert!(job.extra.contains("Review the export"));
    assert!(job.resume.is_none());
    drop(w);
    interrupted(&f, "second", false);
    let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
    w.restore_jobs(&*f).unwrap();
    assert!(w.queue.is_empty());
}

#[test]
fn a_continued_turn_is_told_its_task() {
    // (task tools on, a task receipt exists, expected hint)
    for (mcp, bound, hint) in [
        (true, false, Some("No task is recorded for this request")),
        (true, true, Some("belongs to task #7. Reuse it")),
        (false, false, None),
    ] {
        for restart in [true, false] {
            let f = Fixture::new();
            if mcp {
                fs::write(f.dir.path().join("mcp"), "").unwrap();
            }
            let c = f.context(false);
            let open = || Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
            let (mut w, turn) = interrupted(&f, "first", false);
            if bound {
                let operation = String::from("task_create");
                for item in [
                    ChatItem::EffectStarted {
                        operation: operation.clone(),
                    },
                    ChatItem::EffectEnded {
                        operation,
                        receipt: Some(r#"{"task":7}"#.into()),
                        success: true,
                    },
                ] {
                    w.append(Some(&turn), item, Durability::Sync).unwrap();
                }
            }
            drop(w);
            let mut w = open();
            if restart {
                w.restore_jobs(&*f).unwrap();
            } else {
                w.continue_reply(&*f, Some((f.context(false), &turn)))
                    .unwrap();
            }
            let mut job = w.queue.pop_front().unwrap();
            w.prepare(&*f, &mut job).unwrap();
            assert_eq!(job.input.contains(" task is recorded"), mcp && !bound);
            assert_eq!(job.input.contains("belongs to task"), bound);
            assert!(hint.is_none_or(|text| job.input.contains(text)));
            // The rules and the original request come along with the hint.
            assert_eq!(job.extra.matches("## Rules").count(), 1);
            assert_eq!(job.extra.matches("## Tasks").count(), usize::from(mcp));
            assert!(job.extra.contains("Goal: ") && job.extra.contains("Review the export"));
        }
    }
}

fn tasks(c: &Context) -> Vec<ListTask> {
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    task_list::load(&path).unwrap().tasks
}

/// The list on disk, as the app does it. A `denied` file takes the right away.
pub(super) fn track(
    dir: &std::path::Path,
    c: &Context,
    request: &str,
    turn: &str,
    named: &[u64],
) -> Result<u32, String> {
    if dir.join("denied").exists() {
        return Err("not granted".into());
    }
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root)?;
    let mut list = task_list::load(&path).unwrap();
    let now = drive::activity_time();
    let id = task_list::record_request(&mut list, request, (c.activation, turn), now, named)?;
    fs::write(path, task_list::encode_list(&list).unwrap()).unwrap();
    Ok(id)
}

fn receipts(page: &ChatPage) -> Vec<String> {
    let rows = page.records.iter();
    rows.filter_map(|r| match &r.item {
        ChatItem::EffectEnded {
            operation,
            receipt: Some(receipt),
            ..
        } if operation == "track_turn" => Some(receipt.clone()),
        _ => None,
    })
    .collect()
}

#[test]
fn a_silent_then_continued_turn_gets_one_task_on_every_device() {
    let f = Fixture::new();
    fs::write(f.dir.path().join("mcp"), "").unwrap();
    f.send(true, "one", "fix the silent login\nand its tests");
    f.idle();
    // It stopped, was tracked, and the continuation was told that task.
    assert_eq!(f.starts.load(SeqCst), 2);
    let expected = [r#"{"auto":true,"task":1}"#];
    assert_eq!(receipts(&f.snapshot(false).page), expected);
    *f.slot.lock().unwrap() = None;
    for browser in [true, false] {
        assert_eq!(receipts(&f.snapshot(browser).page), expected);
        f.send(browser, "one", "fix the silent login\nand its tests");
        f.idle();
    }
    let all = tasks(&f.context(false));
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].title, "fix the silent login");
    assert_eq!(all[0].note, "fix the silent login and its tests");
    assert_eq!(all[0].status, task_list::Status::Waiting);
}

#[test]
fn a_restarted_turn_that_waits_for_the_person_is_tracked_once() {
    // (what stands in the way, tasks, notice)
    for (case, count, notice) in [
        ("", 1, None),
        ("off", 0, None),
        ("denied", 0, Some("Its device may not add tasks.")),
        ("full", task_list::MAX_OPEN, Some("The task list is full.")),
    ] {
        let f = Fixture::new();
        let c = f.context(false);
        if case != "off" {
            fs::write(f.dir.path().join("mcp"), "").unwrap();
        }
        if case == "denied" {
            fs::write(f.dir.path().join("denied"), "").unwrap();
        }
        if case == "full" {
            for i in 0..task_list::MAX_OPEN {
                track(
                    f.dir.path(),
                    &c,
                    &format!("Task {i}"),
                    &format!("turn-{i}"),
                    &[],
                )
                .unwrap();
            }
        }
        // The second interruption within ten minutes waits for the person.
        interrupted(&f, "first", false);
        interrupted(&f, "second", false);
        for _ in 0..3 {
            let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
            w.restore_jobs(&*f).unwrap();
            assert!(w.queue.is_empty());
        }
        assert_eq!(tasks(&c).len(), count, "{case}");
        let page = f.snapshot(false).page;
        let notices: Vec<_> = page
            .records
            .iter()
            .filter_map(|r| match &r.item {
                ChatItem::Worker { summary, .. } => Some(summary),
                _ => None,
            })
            .collect();
        assert_eq!(notices.len(), usize::from(notice.is_some()), "{case}");
        assert!(notice.is_none_or(|text| notices[0].ends_with(text)));
    }
}

#[test]
fn a_turn_the_person_stopped_is_not_tracked_after_a_restart() {
    let f = Fixture::new();
    fs::write(f.dir.path().join("mcp"), "").unwrap();
    interrupted(&f, "stop", true);
    f.snapshot(false);
    f.idle();
    assert!(tasks(&f.context(false)).is_empty());
}

#[test]
fn explicit_stop_survives_death_during_cancellation() {
    let f = Fixture::new();
    interrupted(&f, "stop", true);
    f.snapshot(false);
    f.idle();
    assert_eq!(f.starts.load(SeqCst), 0);
}

#[test]
fn a_legacy_interruption_requires_manual_continue() {
    let f = Fixture::new();
    let c = f.context(false);
    let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
    let key = TurnKey {
        space: c.space.clone(),
        activation: 1,
        generation: 1,
        turn: "old".into(),
    };
    w.journal
        .accept(
            "old",
            "prior request",
            &key,
            "desktop",
            ChatEngine::Codex,
            None,
        )
        .unwrap();
    w.state("old", TurnState::Running, None).unwrap();
    drop(w);
    f.snapshot(false);
    f.idle();
    assert_eq!(f.starts.load(SeqCst), 0);
    f.send(false, "queued", "finish");
    f.idle();
    assert_eq!(f.starts.load(SeqCst), 0);
    let action = || ChatAction::ContinueReply {
        turn: "old".into(),
        generation: 1,
    };
    f.call(false, action());
    f.idle();
    assert_eq!(f.starts.load(SeqCst), 2);
    assert!(dispatch_slot(f.slot.clone(), f.clone(), f.context(false), action()).is_err());
}

#[test]
fn restored_choices_and_images_belong_to_the_original_turn() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    for (running, missing) in [(false, false), (true, false), (true, true)] {
        let f = Fixture::new();
        let c = f.context(false);
        let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
        let mut png = vec![];
        png::Encoder::new(&mut png, 1, 1)
            .write_header()
            .unwrap()
            .write_image_data(&[1])
            .unwrap();
        let id = w.journal.stage(&c, &STANDARD.encode(png)).unwrap();
        let choice = |level: &str| ChatRecord {
            version: 1,
            seq: 0,
            revision: 0,
            timestamp_ms: 0,
            turn: None,
            request: None,
            source: "host".into(),
            engine: ChatEngine::Codex,
            model: None,
            item: ChatItem::Choice {
                effort: Some(level.into()),
                pending: true,
                activation: 1,
            },
        };
        let revision = w.journal.append(choice("high"), Durability::Sync).unwrap();
        let key = TurnKey {
            space: c.space.clone(),
            activation: 1,
            generation: 1,
            turn: "photo".into(),
        };
        w.journal
            .submit(
                "image",
                journal::Message {
                    text: "Check [Image #1]",
                    images: std::slice::from_ref(&id),
                    caller: Some(&c),
                },
                &key,
                "desktop",
                ChatEngine::Codex,
                None,
            )
            .unwrap();
        if running {
            w.state("photo", TurnState::Running, None).unwrap();
        }
        w.journal.append(choice("low"), Durability::Sync).unwrap();
        drop(w);
        if missing {
            fs::remove_file(
                journal::directory(&c.workspace, &c.space)
                    .unwrap()
                    .join("media")
                    .join(&id),
            )
            .unwrap();
        }
        let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
        w.restore_jobs(&*f).unwrap();
        if missing {
            assert!(w.queue.is_empty());
            assert!(w.journal.page(None).unwrap().records.iter().any(|r| matches!(&r.item,ChatItem::Turn{state:TurnState::Uncertain,reason:Some(reason),..} if reason=="image_unavailable")));
            w.continue_reply(&*f, Some((f.context(false), "photo")))
                .unwrap();
            assert!(w.queue[0].images.is_empty());
            assert!(w.queue[0].input.contains("images are unavailable"));
            continue;
        }
        let mut job = w.queue.pop_front().unwrap();
        assert_eq!(job.continuing, running);
        assert_eq!(job.effort.as_deref(), Some("high"));
        assert_eq!(job.choice_revision, revision);
        assert_eq!(job.images, [id]);
        w.prepare(&*f, &mut job).unwrap();
        let mut prompt = engine::Prompt::from(job.input.as_str());
        prompt.images = w.journal.images("photo", &job.images).unwrap();
        let context = prompt.context(job.extra);
        assert!(context.contains("[Image #N]"));
        assert!(context.contains("[Image #1]") || prompt.text.contains("[Image #1]"));
    }
}

#[test]
fn manual_continue_after_clear_keeps_its_own_goal_and_cannot_seed_the_new_chat() {
    let f = Fixture::new();
    interrupted(&f, "first", true);
    let c = f.context(false);
    let open = || Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
    let mut w = open();
    let turn = w.journal.interruption().unwrap().unwrap().turn;
    w.new_conversation(&c).unwrap();
    drop(w);
    let mut w = open();
    w.restore_jobs(&*f).unwrap();
    assert!(w.queue.is_empty());
    w.continue_reply(&*f, Some((f.context(false), &turn)))
        .unwrap();
    let mut job = w.queue.pop_front().unwrap();
    w.prepare(&*f, &mut job).unwrap();
    assert!(job.extra.contains("Review the export"));
    w.state(&turn, TurnState::Running, Some("continuing".into()))
        .unwrap();
    w.append(
        Some(&turn),
        ChatItem::Assistant {
            text: "old followup".into(),
            partial: false,
            truncated: false,
            batch: None,
            shape: None,
        },
        Durability::Sync,
    )
    .unwrap();
    w.state(&turn, TurnState::Completed, None).unwrap();
    drop(w);
    let mut w = open();
    w.submit(
        &*f,
        f.context(false),
        ChatAction::SendMessage {
            request: "second".into(),
            text: "finish".into(),
            generation: 1,
            images: vec![],
            choice_revision: None,
        },
    )
    .unwrap();
    assert!(!w.awaiting_continue());
    let mut job = w.queue.pop_front().unwrap();
    w.prepare(&*f, &mut job).unwrap();
    assert!(!job.extra.contains("Review the export") && !job.extra.contains("old followup"));
}

pub(super) fn policy(dir: &std::path::Path) -> context::Policy {
    context::Policy {
        full: dir.join("full").exists(),
        mcp: dir.join("mcp").exists(),
        ..Default::default()
    }
}

pub(super) fn intercept(job: &Job, dir: &std::path::Path) -> Option<Box<dyn Stream>> {
    if kill_at_launch(job) {
        kill_self();
    }
    let silent = job.input.contains("silent") || (job.continuing && dir.join("mute").exists());
    silent.then(|| Box::new(Silent(false)) as Box<dyn Stream>)
}

/// Starts a turn, then reports the silence limit.
struct Silent(bool);
impl Stream for Silent {
    fn silent(&self) -> bool {
        self.0
    }
    fn next(&mut self, _: Duration) -> Result<Option<engine::EngineEvent>, String> {
        if std::mem::replace(&mut self.0, true) {
            return Err("engine_timeout".into());
        }
        Ok(Some(engine::EngineEvent::Started {
            thread: "thread".into(),
            turn: "turn".into(),
        }))
    }
    fn cancel(&mut self) -> Result<(), String> {
        Ok(())
    }
    fn end(self: Box<Self>, _: Duration) -> Result<(), String> {
        Err("uncertain".into())
    }
}

#[test]
fn a_silent_turn_names_its_reason_and_continues_once() {
    for mute in [false, true] {
        let f = Fixture::new();
        if mute {
            fs::write(f.dir.path().join("mute"), "").unwrap();
        }
        f.send(false, "one", "silent");
        f.idle();
        let snapshot = f.snapshot(false);
        let stops = snapshot
            .page
            .records
            .iter()
            .filter(|r| {
                matches!(&r.item, ChatItem::Turn { state: TurnState::Uncertain, reason: Some(reason), .. }
                    if reason == "engine_silent")
            })
            .count();
        // Silent again after the automatic continuation: wait for the person.
        assert_eq!(f.starts.load(SeqCst), 2);
        assert_eq!(stops, if mute { 2 } else { 1 });
        let end = if mute {
            TurnState::Uncertain
        } else {
            TurnState::Completed
        };
        assert_eq!(snapshot.state, Some(end));
    }
}

#[test]
fn image_only_retry_is_scoped_and_never_enqueued_twice() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let f = Fixture::new();
    let c = f.context(true);
    let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
    let mut png = vec![];
    png::Encoder::new(&mut png, 1, 1)
        .write_header()
        .unwrap()
        .write_image_data(&[0])
        .unwrap();
    let data = STANDARD.encode(&png);
    let (ChatReply::ImageAdded { id }, _) = w
        .apply(
            &*f,
            c,
            ChatAction::AddImage {
                generation: 1,
                data: data.clone(),
            },
        )
        .unwrap()
    else {
        panic!()
    };
    let request = |revision| ChatAction::SendMessage {
        generation: 1,
        request: "media".into(),
        text: String::new(),
        images: vec![id.clone()],
        choice_revision: revision,
    };
    assert!(w.apply(&*f, f.context(true), request(None)).is_err());
    assert!(w.apply(&*f, f.context(false), request(Some(0))).is_err());
    let (ChatReply::Accepted { turn, .. }, true) =
        w.apply(&*f, f.context(true), request(Some(0))).unwrap()
    else {
        panic!()
    };
    w.selection.revision += 1;
    assert!(
        matches!(w.apply(&*f,f.context(true),request(Some(0))),Ok((ChatReply::Accepted{turn:t,..},false)) if t==turn)
    );
    assert_eq!(w.queue.len(), 1);
    let read = || ChatAction::ReadImage {
        id: id.clone(),
        turn: turn.clone(),
    };
    assert!(
        matches!(w.apply(&*f,f.context(false),read()),Ok((ChatReply::Image{data:d,..},false)) if d==data)
    );
    f.revoked.store(true, SeqCst);
    assert!(w.apply(&*f, f.context(true), read()).is_err());
    assert!(!w.queue[0].authorized(&*f));
}

#[test]
fn request_tracking_does_not_adopt_a_manual_title() {
    let f = Fixture::new();
    let c = f.context(false);
    let path = task_list::tasklist_path(&c.workspace, &c.space.id, &c.space.root).unwrap();
    let title = "Fix ".to_owned() + &"x".repeat(85);
    let a = format!("{title}\nAndroid");
    let b = format!("{title}\nDesktop");
    let first = track(f.dir.path(), &c, &a, "one", &[]).unwrap();
    let mut list = task_list::load(&path).unwrap();
    let manual =
        task_list::person_create(&mut list, &task_list::one_line(&title, 80), "", 30).unwrap();
    fs::write(&path, task_list::encode_list(&list).unwrap()).unwrap();
    let second = track(f.dir.path(), &c, &b, "two", &[]).unwrap();
    assert_ne!(second, manual.id);
    assert_ne!(first, manual.id);
    assert_ne!(first, second);
    assert_eq!(track(f.dir.path(), &c, &a, "one", &[]), Ok(first));
    assert_eq!(tasks(&c).len(), 3);
    assert_eq!(tasks(&c)[1], manual);
}

#[test]
fn request_tracking_recovers_the_receipt_after_the_list_write() {
    let f = Fixture::new();
    let c = f.context(false);
    fs::write(f.dir.path().join("mcp"), "").unwrap();
    interrupted(&f, "previous", false);
    let (w, turn) = interrupted(&f, "second", false);
    let id = track(f.dir.path(), &c, "Review the export", &turn, &[]).unwrap();
    drop(w);
    for _ in 0..2 {
        let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
        w.restore_jobs(&*f).unwrap();
        let page = w.journal.page(None).unwrap();
        assert_eq!(
            receipts(&page),
            [serde_json::json!({"auto":true,"task":id}).to_string()]
        );
        let actual = page.records.iter().find(|record| {
            matches!(&record.item, ChatItem::EffectEnded { operation, .. } if operation == "track_turn")
        }).unwrap();
        assert_eq!(actual.turn.as_ref(), Some(&turn));
        assert_eq!(
            serde_json::json!({"source":actual.source,"item":actual.item}),
            contract()["tracking"]
        );
        assert_eq!(tasks(&c).len(), 1);
    }
}

#[test]
fn request_tracking_resume_uses_the_saved_task_before_continuing() {
    let f = Fixture::new();
    let c = f.context(false);
    fs::write(f.dir.path().join("mcp"), "").unwrap();
    let (mut w, turn) = interrupted(&f, "first", false);
    w.append(
        Some(&turn),
        ChatItem::EffectStarted {
            operation: "track_turn".into(),
        },
        Durability::Sync,
    )
    .unwrap();
    track(f.dir.path(), &c, "Review the export", &turn, &[]).unwrap();
    drop(w);
    let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
    w.restore_jobs(&*f).unwrap();
    assert_eq!(tasks(&c).len(), 1);
    assert_eq!(
        receipts(&w.journal.page(None).unwrap()),
        [r#"{"auto":true,"task":1}"#]
    );
    assert!(w
        .queue
        .front()
        .unwrap()
        .input
        .contains("belongs to task #1"));
}

#[test]
fn request_tracking_reconciles_assignments_before_resuming_or_tracking() {
    for (resume, admitted) in [(true, true), (true, false), (false, true), (false, false)] {
        let f = Fixture::new();
        let c = f.context(false);
        fs::write(f.dir.path().join("mcp"), "").unwrap();
        if !resume {
            interrupted(&f, "previous", false);
        }
        let (w, turn) = interrupted(&f, "lost", false);
        let key = TurnKey {
            turn,
            space: c.space.clone(),
            activation: c.activation,
            generation: w.change.generation,
        };
        let args = serde_json::json!({"requestId":"lost","name":"oak"});
        let owner = Owner::Bot(c.space.clone(), c.activation);
        let cut = std::panic::catch_unwind(|| {
            journal::receipts::dispatch(&c.workspace, &key, "agent_spawn", &args, |id| {
                if admitted {
                    delegation::approved_request(
                        &c.workspace,
                        Some(&owner),
                        7,
                        "run7",
                        None,
                        true,
                        Some(id),
                    );
                }
                panic!("lost response")
            })
        });
        assert!(cut.is_err());
        drop(w);
        let mut w = Writer::open(&c, journal::open(&c.workspace, &c.space).unwrap()).unwrap();
        w.restore_jobs(&*f).unwrap();
        assert!(tasks(&c).is_empty());
        let page = w.journal.page(None).unwrap();
        let proven = page.records.iter().any(|r|matches!(&r.item, ChatItem::EffectEnded{success:true,receipt:Some(payload),..} if payload.contains("run7")));
        assert_eq!(proven, admitted);
        if resume {
            let input = &w.queue.front().unwrap().input;
            assert!(
                input.contains("request_status") && !input.contains("create one with doneMeans")
            );
            assert_eq!(input.contains("belongs to task #7"), admitted);
        } else {
            assert!(w.queue.is_empty());
        }
    }
}
