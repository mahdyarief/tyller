#[cfg(feature = "native-vt")]
mod native_tests {
    include!("native_session.rs");
}

use super::super::hub::Command;
use super::*;
use crate::modules::pty::hub::{Endpoint, Reply};
use crate::modules::pty::wire::{decode_frames, Ack, Frame, StreamRequest};
use portable_pty::CommandBuilder;
use std::sync::mpsc as std_mpsc;
use std::thread;
use std::time::{Duration, Instant};

struct ChannelReply(std_mpsc::Sender<(u16, Vec<u8>)>);

impl Reply for ChannelReply {
    fn send(self: Box<Self>, status: u16, body: Vec<u8>) {
        let _ = self.0.send((status, body));
    }
}

/// A stand-in for the frontend: opens a stream, polls, acknowledges what
/// it received after every response, and records what arrived.
struct Frontend {
    hub: Hub,
    label: Arc<str>,
    token: u64,
    received: Vec<u8>,
    acked: u64,
    exit: Option<i32>,
    max_in_flight: u64,
    frames_after_exit: usize,
}

impl Frontend {
    fn open(hub: &Hub, label: &str) -> Self {
        let (tx, rx) = std_mpsc::channel();
        let label: Arc<str> = Arc::from(label);
        hub.submit(Command::OpenStream {
            label: label.clone(),
            reply: Box::new(move |token| tx.send(token).unwrap()),
        });
        Self {
            hub: hub.clone(),
            label,
            token: rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap(),
            received: Vec::new(),
            acked: 0,
            exit: None,
            max_in_flight: 0,
            frames_after_exit: 0,
        }
    }

    fn poll_once(&mut self, id: u32, acks: Vec<Ack>) -> Vec<Vec<u8>> {
        let (tx, rx) = std_mpsc::channel();
        self.hub.submit(Command::Request {
            label: self.label.clone(),
            endpoint: Endpoint::Poll,
            request: StreamRequest {
                token: self.token,
                acks,
            },
            reply: Box::new(ChannelReply(tx)),
        });
        let (status, body) = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("a response within 10 s");
        assert_eq!(status, 200);
        let mut payloads = Vec::new();
        for frame in decode_frames(&body).unwrap() {
            match frame {
                Frame::Data {
                    id: i,
                    offset,
                    payload,
                } if i == id => {
                    assert_eq!(self.exit, None, "no data after the exit frame");
                    assert_eq!(offset, self.received.len() as u64, "gapless stream");
                    self.received.extend_from_slice(payload);
                    payloads.push(payload.to_vec());
                }
                Frame::Exit { id: i, code } if i == id => self.exit = Some(code),
                Frame::Sync { .. } => {}
                other => panic!("unexpected frame {other:?}"),
            }
            if self.exit.is_some() {
                self.frames_after_exit += 1;
            }
        }
        payloads
    }

    /// Polls (acknowledging everything received so far) until exit.
    fn run_until_exit(&mut self, id: u32, session: &Session) {
        let mut acks = vec![Ack { id, bytes: 0 }];
        while self.exit.is_none() {
            self.poll_once(id, std::mem::take(&mut acks));
            let in_flight = session.output.diagnostics().in_flight_bytes as u64;
            self.max_in_flight = self.max_in_flight.max(in_flight);
            let end = self.received.len() as u64;
            if end > self.acked {
                self.acked = end;
                acks.push(Ack { id, bytes: end });
            }
        }
    }
}

fn host(id: u32, hub: &Hub) -> (Host, std_mpsc::Receiver<()>) {
    let (reaped, reaped_rx) = std_mpsc::channel();
    (
        Host {
            id,
            owner: Arc::from("main"),
            hub: hub.clone(),
            class: PresentationClass::Focused,
            signal: Arc::new(|_| {}),
            agent_exited: Arc::new(|_| {}),
            notify: Arc::new(|_| {}),
            cwd: Arc::new(|_| false),
            local_host: None,
            pane_id: None,
            link: AgentLink::new(),
            close_agent: None,
            commit_open: None,
            reap: Box::new(move || {
                let _ = reaped.send(());
            }),
            colors: None,
            #[cfg(feature = "native-vt")]
            native: None,
        },
        reaped_rx,
    )
}

fn sh(script: &str) -> CommandBuilder {
    let mut command = CommandBuilder::new("/bin/sh");
    command.arg("-c");
    command.arg(script);
    command
}

fn start(script: &str) -> (Hub, Arc<Session>, Frontend, std_mpsc::Receiver<()>) {
    let hub = Hub::new();
    let frontend = Frontend::open(&hub, "main");
    let (host, reaped) = host(1, &hub);
    let session = spawn_with(host, PtySize::default(), || Ok(sh(script))).unwrap();
    (hub, session, frontend, reaped)
}

#[test]
fn spawned_wsl_session_stores_the_login_shell_instead_of_the_launcher() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().unwrap();
    let launcher = directory.path().join("wsl.exe");
    std::fs::write(&launcher, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();

    for shell in ["/usr/bin/pwsh", "/bin/bash", "/usr/bin/fish"] {
        let hub = Hub::new();
        let mut frontend = Frontend::open(&hub, "main");
        let (host, reaped) = host(1, &hub);
        let session = spawn_with(host, PtySize::default(), || {
            let mut command = CommandBuilder::new("wsl.exe");
            command.env("PATH", directory.path());
            command.env("TYLLER_WSL_LOGIN_SHELL", shell);
            Ok(command)
        })
        .unwrap();
        frontend.run_until_exit(1, &session);
        reaped.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(frontend.exit, Some(0));
        assert_eq!(session.shell_program, shell);
    }
}

#[test]
fn output_arrives_in_order_and_the_exit_frame_follows_every_data_frame() {
    let (_hub, session, mut frontend, reaped) =
        start("printf hello; sleep 0.05; printf ' world'; exit 7");
    frontend.run_until_exit(1, &session);
    assert_eq!(frontend.exit, Some(7));
    assert_eq!(String::from_utf8_lossy(&frontend.received), "hello world");
    assert_eq!(
        frontend.frames_after_exit, 1,
        "nothing follows the exit frame"
    );
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(session.finished.load(Ordering::Acquire));
}

#[test]
fn a_four_mebibyte_flood_is_flow_controlled_and_complete() {
    let (_hub, session, mut frontend, reaped) =
        start("dd if=/dev/zero bs=65536 count=64 2>/dev/null");
    frontend.run_until_exit(1, &session);
    assert_eq!(frontend.exit, Some(0));
    assert_eq!(frontend.received.len(), 4 * 1024 * 1024);
    assert!(frontend.received.iter().all(|byte| *byte == 0));
    assert!(
        frontend.max_in_flight <= tyller_pty_core::output::MAX_IN_FLIGHT_BYTES as u64,
        "in flight {}",
        frontend.max_in_flight
    );
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn output_before_the_receiver_attaches_is_held_not_dropped() {
    let (_hub, session, mut frontend, reaped) = start("printf early; exit 0");
    // The shell is long gone before the frontend announces itself.
    thread::sleep(Duration::from_millis(300));
    assert!(frontend.received.is_empty());
    assert!(!session.finished.load(Ordering::Acquire));
    // A worker's exit is noticed although nobody took its output.
    assert!(session.exited.load(Ordering::Acquire));
    frontend.run_until_exit(1, &session);
    assert_eq!(String::from_utf8_lossy(&frontend.received), "early");
    assert_eq!(frontend.exit, Some(0));
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn a_stalled_parser_cannot_pin_a_flood_forever_when_the_session_is_closed() {
    let (_hub, session, mut frontend, reaped) = start("yes");
    // Attach and read one response, then stop acknowledging entirely.
    frontend.poll_once(1, vec![Ack { id: 1, bytes: 0 }]);
    thread::sleep(Duration::from_millis(200));
    let diagnostics = session.output.diagnostics();
    assert!(diagnostics.in_flight_bytes > 0);
    assert!(
        diagnostics.in_flight_bytes + diagnostics.pending_bytes
            <= tyller_pty_core::output::MAX_BUFFERED_BYTES,
        "backpressure bounds the queue: {} + {}",
        diagnostics.in_flight_bytes,
        diagnostics.pending_bytes
    );
    // What `pty_close` does: close output, kill, then drop the session.
    // Dropping the master hangs up the terminal, which also frees a child
    // blocked on a full output buffer that SIGHUP alone cannot reach.
    session.close_output();
    let _ = session.killer.lock().unwrap().kill();
    drop(session);
    reaped.recv_timeout(Duration::from_secs(10)).unwrap();
}

#[test]
fn writes_are_ordered_through_the_single_writer_thread() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let (_hub, session, mut frontend, reaped) = start("stty raw -echo; printf ready; cat");
    let mut acks = vec![Ack { id: 1, bytes: 0 }];
    let poll = |frontend: &mut Frontend, acks: &mut Vec<Ack>| {
        frontend.poll_once(1, std::mem::take(acks));
        acks.push(Ack {
            id: 1,
            bytes: frontend.received.len() as u64,
        });
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while frontend.received != b"ready" && Instant::now() < deadline {
        poll(&mut frontend, &mut acks);
    }
    // Concurrent callers each wait for their own completion; the writer
    // thread applies them in submission order.
    runtime.block_on(async {
        for chunk in [&b"one "[..], b"two ", b"three"] {
            session.write(chunk.to_vec()).await.unwrap();
        }
    });
    while frontend.received.len() < "readyone two three".len() && Instant::now() < deadline {
        poll(&mut frontend, &mut acks);
    }
    assert_eq!(
        String::from_utf8_lossy(&frontend.received),
        "readyone two three"
    );
    session.close_output();
    let _ = session.killer.lock().unwrap().kill();
    reaped.recv_timeout(Duration::from_secs(10)).unwrap();
}

#[test]
fn terminal_replies_use_the_ordered_input_queue() {
    let (_hub, session, mut frontend, reaped) =
        start("stty raw -echo; printf '\\033[c'; dd bs=1 count=12 2>/dev/null | od -An -c; exit 0");
    frontend.run_until_exit(1, &session);
    let text = String::from_utf8_lossy(&frontend.received).to_string();
    // The DA1 query is answered, not displayed; the reply reached stdin.
    assert!(!text.contains('\u{1b}'), "{text:?}");
    assert!(text.contains('?') && text.contains('c'), "{text:?}");
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
}

fn theme(background: [u8; 3]) -> TerminalColors {
    TerminalColors {
        foreground: [0xfb, 0xfb, 0xfb],
        background,
        cursor: [0xff, 0xff, 0xff],
        palette: [[0; 3]; 16],
    }
}

#[test]
fn colour_queries_get_the_live_theme_before_the_program_gives_up() {
    let hub = Hub::new();
    let mut frontend = Frontend::open(&hub, "main");
    let (mut host, reaped) = host(1, &hub);
    host.colors = Some(theme([0x09, 0x0b, 0x0c]));
    // Two background queries each followed by DA1, the way agent CLIs
    // probe; the theme changes between them (36 + 37 bytes of reply).
    let script = "stty raw -echo; \
            printf '\\033]11;?\\007\\033[c'; \
            dd bs=1 count=36 2>/dev/null | cat -v; \
            dd bs=1 count=1 of=/dev/null 2>/dev/null; \
            printf '\\033]11;?\\033\\\\\\033[c'; \
            dd bs=1 count=37 2>/dev/null | cat -v; exit 0";
    let session = spawn_with(host, PtySize::default(), || Ok(sh(script))).unwrap();
    let first = "^[]11;rgb:0909/0b0b/0c0c^G^[[?62;22;52c";
    let deadline = Instant::now() + Duration::from_secs(10);
    while frontend.received.len() < first.len() && Instant::now() < deadline {
        frontend.poll_once(1, vec![Ack { id: 1, bytes: 0 }]);
    }
    assert_eq!(String::from_utf8_lossy(&frontend.received), first);
    session.set_colors(theme([0xff, 0xff, 0xff])).unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(session.write(vec![b'!'])).unwrap();
    frontend.run_until_exit(1, &session);
    let text = String::from_utf8_lossy(&frontend.received).to_string();
    assert!(!text.contains('\u{1b}'), "a query leaked as text: {text:?}");
    let second = "^[]11;rgb:ffff/ffff/ffff^[\\^[[?62;22;52c";
    assert_eq!(text.trim(), format!("{first}{second}"));
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn dropping_the_session_kills_the_child() {
    let hub = Hub::new();
    let (host, _reaped) = host(2, &hub);
    let session = spawn_with(host, PtySize::default(), || Ok(sh("sleep 30"))).unwrap();
    let pid = session.shell_pid as i32;
    assert!(pid > 0);
    assert_eq!(unsafe { libc::kill(pid, 0) }, 0, "child alive before drop");
    drop(session);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut exited = false;
    while Instant::now() < deadline {
        let mut status = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) };
        // The waiter thread may have reaped it first (ECHILD) or we did.
        if waited == pid || (waited == -1 && unsafe { libc::kill(pid, 0) } != 0) {
            exited = true;
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    assert!(exited, "child still running 5 s after Session drop");
}

#[test]
fn a_shell_that_exits_instantly_is_reaped_after_delivery() {
    let (_hub, session, mut frontend, reaped) = start("exit 0");
    thread::sleep(Duration::from_millis(100));
    assert!(
        !session.finished.load(Ordering::Acquire),
        "exit is held for the frontend"
    );
    frontend.run_until_exit(1, &session);
    assert_eq!(frontend.exit, Some(0));
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
    drop_session(session);
}

/// A reader parked in `push` because the frontend has not caught up.
fn blocked_reader(output: &Arc<OutputQueue>) -> (thread::JoinHandle<()>, std_mpsc::Receiver<bool>) {
    use tyller_pty_core::output::MAX_IN_FLIGHT_BYTES;
    assert!(output.push(&vec![0; MAX_IN_FLIGHT_BYTES]));
    let mut sent = Vec::new();
    output
        .take_into(&mut sent, usize::MAX, Instant::now())
        .unwrap();
    assert!(output.push(&vec![0; MAX_IN_FLIGHT_BYTES]));
    let (done, pushed) = std_mpsc::channel();
    let output = output.clone();
    let reader = thread::spawn(move || {
        done.send(output.push(&[1; 4096])).unwrap();
    });
    assert!(
        pushed.recv_timeout(Duration::from_millis(100)).is_err(),
        "the reader must be waiting for credit"
    );
    (reader, pushed)
}

#[test]
fn closing_the_console_does_not_wait_for_the_frontend_while_holding_the_lifecycle_lock() {
    let output = Arc::new(OutputQueue::new(None));
    let (reader, pushed) = blocked_reader(&output);
    let lifecycle = Arc::new(Mutex::new(()));
    // Stands in for ClosePseudoConsole: it returns only once the reader has
    // taken what conhost still holds. No acknowledgement ever arrives.
    let (closed, closed_rx) = std_mpsc::channel();
    let closer = {
        let (output, lifecycle) = (output.clone(), lifecycle.clone());
        thread::spawn(move || {
            close_pseudoconsole(&output, &lifecycle, || {
                let drained = pushed.recv_timeout(Duration::from_secs(5)).is_ok();
                closed.send(drained).unwrap();
            });
        })
    };
    assert_eq!(
        closed_rx.recv_timeout(Duration::from_secs(10)),
        Ok(true),
        "the close waited on a reader that was blocked on credit"
    );
    closer.join().unwrap();
    reader.join().unwrap();
    // The lock is free again right away for the next terminal.
    let started = Instant::now();
    drop(lock_lifecycle(&lifecycle));
    assert!(started.elapsed() < Duration::from_secs(1));
}

#[test]
fn the_reader_is_released_before_the_lifecycle_lock_is_taken() {
    let output = Arc::new(OutputQueue::new(None));
    let (reader, pushed) = blocked_reader(&output);
    let lifecycle = Arc::new(Mutex::new(()));
    // Another terminal is mid-spawn and holds the lock.
    let spawning = lock_lifecycle(&lifecycle);
    let closer = {
        let (output, lifecycle) = (output.clone(), lifecycle.clone());
        thread::spawn(move || close_pseudoconsole(&output, &lifecycle, || {}))
    };
    assert_eq!(
        pushed.recv_timeout(Duration::from_secs(5)),
        Ok(true),
        "the reader stays blocked while the closer queues for the lock"
    );
    assert!(!closer.is_finished(), "the close still waits its turn");
    drop(spawning);
    closer.join().unwrap();
    reader.join().unwrap();
}

fn host_that_reports_exits(
    id: u32,
    hub: &Hub,
    record_exits: bool,
) -> (Host, std_mpsc::Receiver<()>, std_mpsc::Receiver<u32>) {
    let (reaped, reaped_rx) = std_mpsc::channel();
    let (exited, exited_rx) = std_mpsc::channel();
    let exit_sender = record_exits.then_some(exited);
    (
        Host {
            id,
            owner: Arc::from("main"),
            hub: hub.clone(),
            class: PresentationClass::Focused,
            signal: Arc::new(|_| {}),
            agent_exited: Arc::new(move |id| {
                if let Some(tx) = &exit_sender {
                    let _ = tx.send(id);
                }
            }),
            notify: Arc::new(|_| {}),
            cwd: Arc::new(|_| false),
            local_host: None,
            pane_id: None,
            link: AgentLink::new(),
            close_agent: None,
            commit_open: None,
            reap: Box::new(move || {
                let _ = reaped.send(());
            }),
            colors: None,
            #[cfg(feature = "native-vt")]
            native: None,
        },
        reaped_rx,
        exited_rx,
    )
}

#[test]
fn a_restored_pane_types_its_resume_line_once_the_shell_draws_a_prompt() {
    let hub = Hub::new();
    let mut frontend = Frontend::open(&hub, "main");
    let (host, reaped) = host(2, &hub);
    let written = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let flag = written.clone();
    let resume = ResumeLine {
        line: "echo resumed-ok".into(),
        written: Arc::new(move || {
            flag.fetch_add(1, Ordering::SeqCst);
        }),
    };
    // Two prompt marks, then the shell answers every line it is given:
    // the resume line is typed after the first prompt and never again.
    let session = spawn_with_resume(
        host,
        PtySize::default(),
        || {
            Ok(sh(
                "printf '\\033]133;A\\007'; printf '\\033]133;A\\007'; while read line; do echo \"GOT:$line\"; done",
            ))
        },
        Some(resume),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !String::from_utf8_lossy(&frontend.received).contains("GOT:echo resumed-ok")
        && Instant::now() < deadline
    {
        frontend.poll_once(
            2,
            vec![Ack {
                id: 2,
                bytes: frontend.received.len() as u64,
            }],
        );
    }
    assert!(
        String::from_utf8_lossy(&frontend.received).contains("GOT:echo resumed-ok"),
        "the resume line reached the shell"
    );
    thread::sleep(Duration::from_millis(300));
    let output = String::from_utf8_lossy(&frontend.received).into_owned();
    assert_eq!(
        output.matches("GOT:echo resumed-ok").count(),
        1,
        "typed exactly once, after the first prompt"
    );
    assert_eq!(written.load(Ordering::SeqCst), 1, "the store cleared once");
    session.close_output();
    let _ = session.killer.lock().unwrap().kill();
    let _ = reaped;
}

#[test]
fn a_resume_line_armed_after_the_first_prompt_is_still_typed() {
    let hub = Hub::new();
    let mut frontend = Frontend::open(&hub, "main");
    let (host, _reaped) = host(5, &hub);
    let session = spawn_with(host, PtySize::default(), || {
        Ok(sh(
            "printf '\\033]133;A\\007READY'; while read line; do echo \"GOT:$line\"; done",
        ))
    })
    .unwrap();
    let mut wait_for = |text: &str| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !String::from_utf8_lossy(&frontend.received).contains(text) {
            assert!(Instant::now() < deadline, "no {text}");
            frontend.poll_once(
                5,
                vec![Ack {
                    id: 5,
                    bytes: frontend.received.len() as u64,
                }],
            );
        }
    };
    wait_for("READY");
    session.arm_resume(ResumeLine {
        line: "late".into(),
        written: Arc::new(|| {}),
    });
    wait_for("GOT:late");
    session.close_output();
    let _ = session.killer.lock().unwrap().kill();
}

#[test]
fn a_resume_line_that_never_reached_the_shell_keeps_its_session() {
    // The input queue can be full; the store must not forget a session
    // nobody resumed.
    let written = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let flag = written.clone();
    let forget = Arc::new(move || {
        flag.fetch_add(1, Ordering::SeqCst);
    });
    forget_after_send(false, &*forget);
    assert_eq!(
        written.load(Ordering::SeqCst),
        0,
        "a dropped line forgets nothing"
    );
    forget_after_send(true, &*forget);
    assert_eq!(
        written.load(Ordering::SeqCst),
        1,
        "a sent line forgets once"
    );
}

#[test]
fn an_agent_seen_to_exit_forgets_its_session() {
    let hub = Hub::new();
    let (host, _reaped, exited) = host_that_reports_exits(3, &hub, true);
    // The shell integration says `claude` started, then that the command
    // ended: the agent's conversation is over, so its session is cleared.
    let session = spawn_with(host, PtySize::default(), || {
        Ok(sh(
            "printf '\\033]133;C;claude\\007'; sleep 0.1; printf '\\033]133;D;0\\007'; sleep 5",
        ))
    })
    .unwrap();
    assert_eq!(
        exited.recv_timeout(Duration::from_secs(5)).unwrap(),
        3,
        "the pane's shell said the agent exited"
    );
    assert!(
        exited.recv_timeout(Duration::from_millis(300)).is_err(),
        "a session is forgotten once"
    );
    session.close_output();
    let _ = session.killer.lock().unwrap().kill();
}

#[test]
fn a_shell_that_ends_is_not_an_agent_exit() {
    let hub = Hub::new();
    let mut frontend = Frontend::open(&hub, "main");
    let (host, reaped, exited) = host_that_reports_exits(4, &hub, true);
    // An app quit hangs every agent up, so the end of the shell must not
    // count: those are the sessions a restart resumes.
    let session = spawn_with(host, PtySize::default(), || {
        Ok(sh("printf '\\033]133;C;claude\\007'; exit 0"))
    })
    .unwrap();
    frontend.run_until_exit(4, &session);
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        exited.recv_timeout(Duration::from_millis(300)).is_err(),
        "the shell ending is not the agent ending"
    );
    session.close_output();
}

#[test]
fn the_close_runs_exactly_once_and_under_the_lock() {
    let output = OutputQueue::new(None);
    let lifecycle = Mutex::new(());
    let mut ran = 0;
    close_pseudoconsole(&output, &lifecycle, || {
        ran += 1;
        assert!(lifecycle.try_lock().is_err(), "the close holds the lock");
    });
    assert_eq!(ran, 1);
    assert!(lifecycle.try_lock().is_ok(), "released afterwards");
}

#[test]
fn a_panic_during_a_close_does_not_poison_later_terminals() {
    let output = OutputQueue::new(None);
    let lifecycle = Mutex::new(());
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        close_pseudoconsole(&output, &lifecycle, || panic!("conhost vanished"));
    }));
    assert!(panicked.is_err());
    assert!(lifecycle.is_poisoned());
    let mut ran = false;
    close_pseudoconsole(&output, &lifecycle, || ran = true);
    assert!(ran);
    drop(lock_lifecycle(&lifecycle));
}

#[test]
fn a_folder_is_recorded_once_per_change_and_never_from_another_host() {
    let hub = Hub::new();
    let mut frontend = Frontend::open(&hub, "main");
    let (mut host, _reaped) = host(3, &hub);
    let (moved, moves) = std_mpsc::channel();
    host.local_host = Some("box".into());
    host.cwd = Arc::new(move |cwd| moved.send(cwd.to_owned()).is_ok());
    // Each report is read on its own, so none is merged with the next.
    let script = "for uri in box/a box/a other/b box/a box/c; do \
        printf '\\033]133;D;0\\033\\\\\\033]7;file://%s\\033\\\\\\033]133;A\\033\\\\' $uri; sleep 0.1; done";
    let session = spawn_with(host, PtySize::default(), || Ok(sh(script))).unwrap();
    frontend.run_until_exit(3, &session);
    assert_eq!(moves.try_iter().collect::<Vec<_>>(), ["/a", "/c"]);
    assert_eq!(session.cwd.lock().unwrap().as_deref(), Some("/c"));
}

/// A real bash with the shipped integration: typed names, repeats that history
/// drops, private lines, plain commands and a wrapper all end up right.
#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "needs PS0 (bash 4.4); the /bin/bash of macOS is 3.2"
)]
fn an_agent_typed_in_bash_starts_and_exits_and_plain_commands_do_not() {
    use std::os::unix::fs::PermissionsExt;
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    for (name, body) in [
        ("codex", "#!/bin/bash\nsleep 1.2\n"),
        ("wrap", "#!/bin/bash\ncodex\n"),
    ] {
        std::fs::write(bin.join(name), body).unwrap();
        std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(
        home.path().join(".bashrc"),
        "HISTCONTROL=ignoreboth\nalias cx=codex\n",
    )
    .unwrap();
    let rc = home.path().join("rc");
    std::fs::write(
        &rc,
        include_str!("../../../../crates/tyller-pty-core/src/scripts/bashrc.bash"),
    )
    .unwrap();

    let hub = Hub::new();
    let (mut host, _reaped) = host(1, &hub);
    let (tx, transitions) = std_mpsc::channel();
    let tx = Mutex::new(tx);
    host.signal = Arc::new(move |t| tx.lock().unwrap().send(t).unwrap());
    let session = spawn_with(host, PtySize::default(), || {
        let mut command = CommandBuilder::new("/bin/bash");
        command.args(["--rcfile", rc.to_str().unwrap(), "-i"]);
        command.env("HOME", home.path());
        command.env("PATH", format!("{}:/usr/bin:/bin", bin.display()));
        Ok(command)
    })
    .unwrap();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let run = |line: &str, seconds: f32| {
        runtime
            .block_on(session.write(format!("{line}\r").into_bytes()))
            .unwrap();
        thread::sleep(Duration::from_secs_f32(seconds));
        transitions.try_iter().collect::<Vec<_>>()
    };
    let codex = || {
        vec![
            Transition::Started {
                agent: "codex".into(),
            },
            Transition::Exited,
        ]
    };
    assert_eq!(run("true", 0.5), []);
    assert_eq!(run("codex", 2.0), codex(), "named by the shell");
    assert_eq!(run("codex", 2.0), codex(), "a repeat history dropped");
    assert_eq!(run(" ls codex; sleep 0.9", 1.4), [], "a private plain line");
    assert_eq!(run(" wrap", 2.0), codex(), "a wrapper's child");
    assert_eq!(run("wrap", 2.0), codex(), "a wrapper's entry");
    assert_eq!(run("cx", 2.0), codex(), "an alias");
    assert_eq!(
        run("cat codex; sleep 0.9", 1.4),
        [],
        "a plain command naming an agent"
    );
    assert_eq!(run("echo codex; false", 0.5), []);
    run("echo status=$?", 0.5);
    let shown = String::from_utf8_lossy(&session.replay_snapshot().2).into_owned();
    assert!(
        shown.contains("status=1"),
        "the marker keeps the exit status: {shown:?}"
    );
    assert!(
        shown.contains("\u{1b}]133;C;echo codex; false\u{7}"),
        "{shown:?}"
    );
    assert!(
        !shown.contains("133;C;ls") && !shown.contains("133;C; ls"),
        "{shown:?}"
    );
    session.close_output();
    let _ = session.killer.lock().unwrap().kill();
}

#[test]
fn only_whole_wheel_reports_do_not_count_as_typed() {
    for wheel in [
        "\x1b[<64;1;1M",
        "\x1b[<65;120;40M\x1b[<65;120;40M",
        "\x1b[<92;3;4M",
        "\x1b[M`!!",
        "\x1b[Ma!!\x1b[<64;1;1M",
    ] {
        assert!(only_wheel_reports(wheel.as_bytes()), "{wheel:?}");
    }
    for typed in [
        "",
        "a",
        "\x1b[A",
        "\x1b[<64;1;1m",
        "\x1b[<0;1;1M",
        "\x1b[<66;1;1M",
        "\x1b[<96;1;1M",
        "\x1b[<64;1;1",
        "\x1b[<64;1M",
        "\x1b[<64;;1M",
        "\x1b[<64;1;1Mq",
        "q\x1b[<64;1;1M",
        "\x1b[<64;1;1M\x1b[<0;1;1M",
        "\x1b[M !!",
        "\x1b[M`!",
        "\x1b[M",
    ] {
        assert!(!only_wheel_reports(typed.as_bytes()), "{typed:?}");
    }
}

#[test]
fn clicks_scrolling_and_answers_to_queries_are_not_typing() {
    for quiet in [
        "",
        "\x1b[I",
        "\x1b[O",
        "\x1b[<0;12;7M\x1b[<0;12;7m",
        "\x1b[<64;1;1M",
        "\x1b[M !!",
        "\x1b[32;12;7M",
        "\x1b[?1;2c",
        "\x1b[>0;276;0c",
        "\x1b[24;80R",
        "\x1b[0n",
        "\x1b[?2004;1$y",
        "\x1b[8;24;80t",
        "\x1b]11;rgb:0000/0000/0000\x07",
        "\x1b]10;rgb:ffff/ffff/ffff\x1b\\",
        "\x1bP1+r544e=787465726d\x1b\\",
        "\x1b[A\x1b[A",
        "\x1bOB",
    ] {
        assert!(only_reports(quiet.as_bytes()), "{quiet:?}");
    }
    for typed in [
        "a",
        "\r",
        "\x03",
        "\x1b",
        "\x1b[C",
        "\x1b[3~",
        "\x1b[97;5u",
        "\x1b[200~hello\x1b[201~",
        "\x1b[<0;1;1Mq",
        "\x1b]11;rgb:0",
        "\x1b[M !",
        "é",
    ] {
        assert!(!only_reports(typed.as_bytes()), "{typed:?}");
    }
}

#[test]
fn an_enter_is_told_apart_from_a_paste_and_from_keys_that_submit_nothing() {
    let bytes = |text: &str| entered(&InputPayload::Bytes(text.as_bytes().to_vec()));
    assert_eq!(bytes("\r"), (1, true));
    assert_eq!(bytes("\x1b[13u"), (0, true));
    assert_eq!(
        bytes("\x1b[200~a\rb\x1b[201~"),
        (15, false),
        "a paste alone sends nothing"
    );
    assert_eq!(bytes("\x1b[200~a\x1b[201~\r"), (14, true));
    for quiet in ["\x1b\r", "\x1b[13;2u", "\x1b[C", "\x1b[3~"] {
        assert_eq!(bytes(quiet), (0, false), "{quiet:?}");
    }
    #[cfg(feature = "native-vt")]
    {
        use super::super::native_input::NativeInput as Input;
        let key = |key, action, mods, utf8: &str| {
            entered(&InputPayload::Native(Input::Key {
                key,
                action,
                mods,
                utf8: Some(utf8.into()),
                unshifted_codepoint: None,
                fallback: None,
            }))
        };
        assert_eq!(key(58, 1, 0, "\r"), (0, true));
        assert_eq!(key(97, 1, 32, "\r"), (0, true), "Num Lock is on");
        assert_eq!(key(58, 1, 1, "\r"), (0, false), "Shift+Enter is a new line");
        assert_eq!(key(58, 0, 0, ""), (0, false), "released");
        assert_eq!(key(20, 1, 0, "é"), (2, false));
        let text = || "do it".to_owned();
        assert_eq!(
            entered(&InputPayload::Native(Input::Paste { text: text() })),
            (5, false)
        );
        assert_eq!(
            entered(&InputPayload::Native(Input::Submit { text: text() })),
            (5, true)
        );
    }
}

#[test]
fn a_continued_agent_never_streams_its_session_id() {
    let hub = Hub::new();
    let mut frontend = Frontend::open(&hub, "main");
    let (host, reaped) = host(1, &hub);
    // In one piece, over two reads, in a title, and cut off by the exit.
    let script = "printf 'a made-up-id b made-'; sleep 0.05; printf 'up-id c'; \
        printf '\\033]0;made-up-id\\007 made-up'; exit 3";
    let session =
        spawn_with_redaction(host, PtySize::default(), || Ok(sh(script)), b"made-up-id").unwrap();
    frontend.run_until_exit(1, &session);
    assert_eq!(frontend.exit, Some(3));
    assert_eq!(
        String::from_utf8_lossy(&frontend.received),
        "a [redacted] b [redacted] c\x1b]0;[redacted]\x07 made-up"
    );
    reaped.recv_timeout(Duration::from_secs(5)).unwrap();
}
