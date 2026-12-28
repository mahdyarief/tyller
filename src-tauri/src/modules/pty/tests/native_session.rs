use super::*;
use crate::modules::pty::native::{NativeIntent, NativeModel};

#[test]
fn a_hidden_real_pty_replies_without_visiting_the_webview_and_renders_on_show() {
    let hub = Hub::new();
    let frontend = Frontend::open(&hub, "main");
    let (mut host, reaped) = host(1, &hub);
    host.class = PresentationClass::Hidden;
    let size = PtySize {
        rows: 4,
        cols: 12,
        pixel_width: 0,
        pixel_height: 0,
    };
    host.native = Some(NativeModel::new(size.cols, size.rows, None, false).unwrap());
    let session = spawn_with(host, size, || {
        Ok(sh(
            "stty raw -echo; printf '\\033[6n'; reply=$(dd bs=1 count=6 2>/dev/null); \
         if [ \"$reply\" != \"$(printf '\\033[1;1R')\" ]; then exit 9; fi; \
         printf 'READY'; dd bs=1 count=1 of=/dev/null 2>/dev/null",
        ))
    })
    .unwrap();

    // The shell must consume the native parser's reply before any frame is
    // requested. Its next output remains readable from the hidden model.
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        let slot = session.native.as_ref().unwrap().model.lock().unwrap();
        if slot
            .as_ref()
            .unwrap()
            .terminal
            .text(
                tyller_vt::Cell { row: 0, col: 0 },
                tyller_vt::Cell { row: 0, col: 4 },
            )
            .unwrap()
            == b"READY"
        {
            break;
        }
        drop(slot);
        thread::sleep(Duration::from_millis(5));
    }
    let poll = |acks| {
        let (tx, rx) = std_mpsc::channel();
        hub.submit(Command::Request {
            label: frontend.label.clone(),
            endpoint: Endpoint::Poll,
            request: StreamRequest {
                token: frontend.token,
                acks,
            },
            reply: Box::new(ChannelReply(tx)),
        });
        let (status, body) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(status, 200);
        body
    };
    assert_eq!(session.output.summary().sent, 0);
    hub.submit(Command::SetPresentation {
        label: frontend.label.clone(),
        ids: vec![1],
        class: PresentationClass::Focused,
        seq: 1,
    });
    assert_eq!(
        decode_frames(&poll(vec![Ack { id: 1, bytes: 0 }])).unwrap(),
        [
            Frame::NativeReset { id: 1, offset: 0 },
            Frame::NativeDirty { id: 1 }
        ]
    );

    session.native_tick(false);
    let body = poll(Vec::new());
    let decoded = decode_frames(&body).unwrap();
    let [Frame::Native {
        offset: 0, payload, ..
    }] = decoded.as_slice()
    else {
        panic!("expected a native frame: {decoded:?}");
    };
    assert_eq!(&payload[4..8], b"TVT\x01");
    assert_eq!(
        u32::from_le_bytes(payload[14..18].try_into().unwrap()),
        2,
        "initial GPU glyph epoch"
    );
    assert_eq!(
        u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize,
        payload.len()
    );
    assert_ne!(
        u16::from_le_bytes(payload[8..10].try_into().unwrap()) & 1,
        0
    );
    // Each of the five distinct ASCII glyphs occupies one glyph table entry.
    let glyphs = u32::from_le_bytes(payload[28..32].try_into().unwrap());
    assert_eq!(glyphs, 5);
    let text: Vec<_> = payload[42..42 + glyphs as usize * 16]
        .as_chunks::<16>()
        .0
        .iter()
        .map(|glyph| glyph[12])
        .collect();
    assert_eq!(text, b"READY");

    tauri::async_runtime::block_on(session.write(vec![b'x'])).unwrap();
    let mut end = payload.len() as u64;
    loop {
        let body = poll(vec![Ack { id: 1, bytes: end }]);
        let frames = decode_frames(&body).unwrap();
        if frames
            .iter()
            .any(|frame| matches!(frame, Frame::Exit { id: 1, code: 0 }))
        {
            break;
        }
        assert!(!frames
            .iter()
            .any(|frame| matches!(frame, Frame::Exit { .. })));
        for frame in frames {
            match frame {
                Frame::NativeDirty { .. } => session.native_tick(false),
                Frame::Native {
                    offset, payload, ..
                } => {
                    assert_eq!(offset, end);
                    end += payload.len() as u64;
                }
                Frame::Sync { .. } => {}
                other => panic!("unexpected frame {other:?}"),
            }
        }
    }
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn a_shell_that_exits_hidden_reports_exit_without_presenting_a_frame() {
    let hub = Hub::new();
    let mut frontend = Frontend::open(&hub, "main");
    let (mut host, reaped) = host(1, &hub);
    host.class = PresentationClass::Hidden;
    let size = PtySize {
        rows: 4,
        cols: 12,
        pixel_width: 0,
        pixel_height: 0,
    };
    host.native = Some(NativeModel::new(size.cols, size.rows, None, false).unwrap());
    let session = spawn_with(host, size, || Ok(sh("printf 'last'; exit 3"))).unwrap();
    let payloads = frontend.poll_once(1, vec![Ack { id: 1, bytes: 0 }]);
    assert_eq!(frontend.exit, Some(3));
    assert!(payloads.is_empty());
    assert_eq!(session.output.summary().sent, 0);
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(session.finished.load(Ordering::Acquire));
}

#[test]
fn init_error_and_panic_have_a_fallback_signal() {
    let error = init_native(|| NativeModel::new(0, 4, None, false)).err();
    assert_eq!(
        error.as_deref(),
        Some("native terminal initialization failed: Invalid native terminal dimensions")
    );
    let panic = init_native(|| panic!("injected init panic")).err();
    assert_eq!(
        panic.as_deref(),
        Some("native terminal initialization failed: terminal panicked")
    );
}

#[test]
fn native_faults_close_only_the_failed_pane_and_leave_the_stream_alive() {
    let hub = Hub::new();
    let frontend = Frontend::open(&hub, "main");
    let size = PtySize {
        rows: 4,
        cols: 12,
        pixel_width: 0,
        pixel_height: 0,
    };
    let (mut affected, reaped) = host(1, &hub);
    affected.class = PresentationClass::Hidden;
    let mut model = NativeModel::new(size.cols, size.rows, None, false).unwrap();
    model
        .terminal
        .set_clipboard_writer(|_| panic!("injected clipboard callback panic"));
    affected.native = Some(model);
    // Read input before emitting the callback so the test can also check that
    // a rejected native request leaves the pane usable.
    let affected = spawn_with(affected, size, || {
        Ok(sh(
            "read start; printf '\\033]52;c;aGVsbG8=\\007'; read end",
        ))
    })
    .unwrap();
    let (mut unaffected, peer_reaped) = host(2, &hub);
    unaffected.class = PresentationClass::Hidden;
    unaffected.native = Some(NativeModel::new(size.cols, size.rows, None, false).unwrap());
    let unaffected = spawn_with(unaffected, size, || {
        Ok(sh("read start; printf 'healthy'; read end"))
    })
    .unwrap();

    assert_eq!(
        affected.resize(PtySize { cols: 0, ..size }).unwrap_err(),
        "Invalid native terminal dimensions"
    );
    assert!(affected.output.summary().failure.is_none());
    tauri::async_runtime::block_on(affected.write(b"start\n".to_vec())).unwrap();
    let mut acks = vec![Ack { id: 1, bytes: 0 }, Ack { id: 2, bytes: 0 }];
    let mut failures = 0;
    loop {
        let (tx, rx) = std_mpsc::channel();
        hub.submit(Command::Request {
            label: frontend.label.clone(),
            endpoint: Endpoint::Poll,
            request: StreamRequest {
                token: frontend.token,
                acks: std::mem::take(&mut acks),
            },
            reply: Box::new(ChannelReply(tx)),
        });
        let (status, body) = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(status, 200);
        let mut exited = false;
        for frame in decode_frames(&body).unwrap() {
            match frame {
                Frame::Failed { id: 1, reason } => {
                    assert_eq!(reason, "Native terminal failed");
                    failures += 1;
                    // A presentation update cannot reactivate the failed queue.
                    affected.output.set_native_visible(true, Instant::now());
                    assert!(!affected.output.summary().native_needs_frame);
                }
                Frame::Exit { id: 1, code: -1 } => exited = true,
                other => panic!("unexpected frame {other:?}"),
            }
        }
        if exited {
            break;
        }
    }
    assert_eq!(failures, 1);
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(
        affected.native.as_ref().unwrap().run("test", |_| {
            panic!("failed pane must never reenter Ghostty");
        }),
        Err::<(), _>("Native terminal failed".into())
    );

    tauri::async_runtime::block_on(unaffected.write(b"start\n".to_vec())).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let text = unaffected
            .native_intent(NativeIntent::Tail { lines: 4 })
            .unwrap()
            .unwrap();
        if text.contains("healthy") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "peer pane failed to parse output"
        );
        thread::sleep(Duration::from_millis(5));
    }

    // A native error is also fatal, including when no Rust panic occurs.
    let failed = unaffected.native.as_ref().unwrap().run("capture", |_| {
        Err::<(), _>(NativeFailure::fault("injected capture error"))
    });
    assert_eq!(failed.unwrap_err(), "Native terminal failed");
    assert_eq!(
        unaffected.output.summary().failure,
        Some("Native terminal failed")
    );
    // Only waiter completion needs to be checked here. Its exit has no
    // outstanding frame bytes and completion releases it after close.
    unaffected.close_output();
    peer_reaped.recv_timeout(Duration::from_secs(5)).unwrap();
}

/// The log a viewer replays, once it lost its front inside a program that
/// prints only changes, is a whole terminal again.
#[test]
fn a_cut_log_is_rebuilt_from_the_model() {
    let hub = Hub::new();
    let (mut host, _reaped) = host(1, &hub);
    host.class = PresentationClass::Hidden;
    let size = PtySize { rows: 10, cols: 40, pixel_width: 0, pixel_height: 0 };
    host.native = Some(NativeModel::new(size.cols, size.rows, None, false).unwrap());
    let session = spawn_with(host, size, || {
        Ok(sh("stty raw -echo; printf 'shell text\\r\\n\\033[?1049h\\033[?1000h\\033[?25l\\033[H\\033[44mheader'; \
         read -r _; yes \"$(printf '\\033[3;1H\\033[38;2;1;2;3mchange')\" | head -c 2600000; \
         printf '\\033[4;1Hflooded'; read -r _; printf '\\033[?1000l\\033[?1049lback'; read -r _"))
    })
    .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let enter = || runtime.block_on(session.write(b"\n".to_vec())).unwrap();
    let until = |text: &str| {
        let start = Instant::now();
        loop {
            let view = session.replay_view();
            if view.bytes.windows(text.len()).any(|part| part == text.as_bytes()) {
                return view;
            }
            assert!(start.elapsed() < Duration::from_secs(30), "no {text:?}");
            thread::sleep(Duration::from_millis(20));
        }
    };
    let drawn = |view: &crate::modules::pty::queue::ReplayLog| {
        let (_, cols, rows) = *view.sizes.last().unwrap_or(&(0, 40, 10));
        let mut viewer = tyller_vt::Terminal::new(cols, rows, 10_000).unwrap();
        viewer.write(&view.bytes);
        viewer
    };
    let text = |viewer: &tyller_vt::Terminal, row| {
        let end = tyller_vt::Cell { row, col: 9 };
        String::from_utf8(viewer.text(tyller_vt::Cell { row, col: 0 }, end).unwrap()).unwrap()
    };

    let whole = until("header");
    assert!(!whole.cut && whole.sizes.is_empty(), "an uncut log stays as it was");
    enter();
    let view = until("flooded");
    assert!(!view.cut && view.bytes.len() < 10_000, "{}", view.bytes.len());
    assert_eq!(view.sizes, vec![(0, 40, 10)]);
    let viewer = drawn(&view);
    assert_eq!(text(&viewer, 0).trim_end(), "header");
    assert_eq!(text(&viewer, 2).trim_end(), "change");
    assert!(viewer.mode(1000, false).unwrap() && !viewer.mode(25, false).unwrap());

    // Another viewer's grid, then the end of the program.
    session.resize(PtySize { rows: 12, cols: 50, pixel_width: 0, pixel_height: 0 }).unwrap();
    assert_eq!(session.replay_view().sizes, vec![(0, 50, 12)]);
    enter();
    let viewer = drawn(&until("back"));
    assert_eq!(text(&viewer, 0).trim_end(), "shell text");
    assert_eq!(text(&viewer, 1).trim_end(), "back");
    assert!(!viewer.mode(1000, false).unwrap());
    session.close_output();
    let _ = session.killer.lock().unwrap().kill();
}

/// `cargo test -p tyller --lib model_flood -- --ignored --nocapture`
#[test]
#[ignore = "measurement"]
fn model_flood() {
    let queue = OutputQueue::new(None);
    queue.enable_native();
    let mut model = NativeModel::new(120, 40, None, false).unwrap();
    let read = b"\x1b[38;2;1;2;3mword \x1b[0mand more text on this line\r\n".repeat(320);
    let start = Instant::now();
    for _ in 0..1000 {
        model.feed(&read, &queue);
    }
    println!("{} MiB fed in {:?}", (read.len() * 1000) >> 20, start.elapsed());
    let start = Instant::now();
    let frozen = model.terminal.freeze().unwrap();
    let locked = start.elapsed();
    let bytes = frozen.replay().unwrap().len();
    println!("snapshot: locked {locked:?}, whole {:?}, {bytes} bytes", start.elapsed());
}

const STARTUP: &[u8] = b"\x1b[?2031h\x1b[2;1H\x1b[>0q\x1b[6n\x1b[?1016$p\x1b[?2027$p\x1b[?2031$p\x1b[?1004$p\x1b[?2004$p\x1b[?2026$p\x1b[?u\x1b[H\x1b[6n\x1b[6n\x1b[14t\x1b_Gi=31337,a=q,t=d,f=24,s=1,v=1;AAAA\x1b\\\x1b[c";

#[test]
fn hosted_replay_answers_only_live_queries() {
    use crate::modules::pty::{
        hosted::tests::{connect_agent, HOST_CAPS},
        hosted_session,
    };
    use tyller_remote_protocol::client::PtyEvent;

    struct Capture(std_mpsc::Sender<Vec<u8>>);
    impl std::io::Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.send(bytes.to_vec()).unwrap();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let size = PtySize {
        cols: 87,
        rows: 51,
        ..Default::default()
    };
    let mut answers = Vec::new();
    for _ in 0..3 {
        let hub = Hub::new();
        let (mut owner, _reaped) = host(1, &hub);
        owner.native = Some(NativeModel::new(size.cols, size.rows, None, false).unwrap());
        let (ws, _agent) = connect_agent(&HOST_CAPS, &[]);
        let (events, rx) = std_mpsc::channel();
        let (tx, writes) = std_mpsc::channel();
        let mut history = vec![0; 20_000];
        history.extend_from_slice(STARTUP);
        let mut parts = hosted_session::parts(ws, 7, rx, history, size, "sh".into());
        parts.writer = Box::new(Capture(tx));
        let session = run(owner, parts, None).unwrap();
        events.send(PtyEvent::Data(b"\x1b[5n".to_vec())).unwrap();
        loop {
            let bytes = writes.recv_timeout(Duration::from_secs(5)).unwrap();
            if bytes == b"\x1b[0n" {
                break;
            }
            answers.push(String::from_utf8(bytes).unwrap());
        }
        // Two viewers reading the log never cause another answer.
        for _ in 0..2 {
            assert!(session.replay_snapshot().2.ends_with(b"\x1b[5n"));
        }
        events.send(PtyEvent::Data(STARTUP.to_vec())).unwrap();
        assert_eq!(writes.recv_timeout(Duration::from_secs(5)).unwrap(),
            b"\x1bP>|libghostty\x1b\\\x1b[2;1R\x1b[?1016;2$y\x1b[?2027;2$y\x1b[?2031;1$y\x1b[?1004;2$y\x1b[?2004;2$y\x1b[?2026;2$y\x1b[?0u\x1b[1;1R\x1b[1;1R\x1b[4;51;87t\x1b_Gi=31337;OK\x1b\\\x1b[?62;22;52c");
        events
            .send(PtyEvent::Exit {
                code: Some(0),
                reason: None,
            })
            .unwrap();
    }
    assert!(answers.is_empty(), "{answers:?}");
}
