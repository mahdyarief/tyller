use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc as std_mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize};

use super::*;
use crate::modules::pty::agent_detect::AgentLink;
use crate::modules::pty::hub::Hub;
use crate::modules::pty::native::{NativeIntent, NativeModel};
use crate::modules::pty::native_input::NativeInput;
use crate::modules::pty::presentation::PresentationClass;
use crate::modules::pty::session::{spawn_with, Host, Session};

struct Spawned {
    session: Arc<Session>,
    reaped: std_mpsc::Receiver<()>,
    _dir: tempfile::TempDir,
    log: std::path::PathBuf,
}

fn quoted(path: &Path) -> String {
    format!("'{}'", path.display())
}

fn spawn_script(script: &str, cols: u16, rows: u16) -> Spawned {
    spawn_terminal(script, cols, rows, true)
}

fn spawn_terminal(script: &str, cols: u16, rows: u16, native: bool) -> Spawned {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log");
    let script = script.replace("{LOG}", &quoted(&log));
    let hub = Hub::new();
    let (reaped, reaped_rx) = std_mpsc::channel();
    let host = Host {
        id: 1,
        owner: Arc::from("main"),
        hub: hub.clone(),
        class: PresentationClass::Hidden,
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
        native: native.then(|| NativeModel::new(cols, rows, None, false).unwrap()),
    };
    let size = PtySize {
        cols,
        rows,
        pixel_width: 0,
        pixel_height: 0,
    };
    let mut command = CommandBuilder::new("/bin/sh");
    command.arg("-c");
    command.arg(&script);
    command.cwd(dir.path());
    let session = spawn_with(host, size, || Ok(command)).unwrap();
    Spawned {
        session,
        reaped: reaped_rx,
        _dir: dir,
        log,
    }
}

fn timing() -> Timing {
    Timing {
        poll: Duration::from_millis(15),
        ready_reads: 3,
        ready_limit: Duration::from_millis(1000),
        proof_limit: Duration::from_millis(1000),
        queue_limit: Duration::from_secs(5),
    }
}

fn block_on<F: std::future::Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap()
        .block_on(future)
}

fn screen(session: &Session) -> String {
    session
        .native_intent(NativeIntent::Tail { lines: 24 })
        .unwrap()
        .unwrap_or_default()
}

fn wait_screen(session: &Session, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let text = screen(session);
        if text.contains(needle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "screen missing {needle:?}: {text:?}"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn log_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// The last part of a long log: a CI runner needs many minutes for one line of a megabyte.
fn end_of(text: &str) -> &str {
    text.get(text.len().saturating_sub(300)..).unwrap_or(text)
}

fn wait_log(path: &Path, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let text = log_text(path);
        if text.contains(needle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "log missing {needle:?}: {:?}",
            end_of(&text)
        );
        thread::sleep(Duration::from_millis(10));
    }
}

fn run_brief(
    session: Arc<Session>,
    text: &'static str,
    still: impl Fn() -> bool + Send + 'static,
    timing: Timing,
) -> std_mpsc::Receiver<TypeBrief> {
    let (tx, rx) = std_mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(session.type_brief_with(text, still, timing));
    });
    rx
}

fn result(rx: std_mpsc::Receiver<TypeBrief>) -> TypeBrief {
    rx.recv_timeout(Duration::from_secs(5))
        .expect("type_brief finished")
}

fn stop(spawned: &Spawned) {
    spawned.session.close_output();
    let _ = spawned.session.killer.lock().unwrap().kill();
    let _ = spawned.reaped.recv_timeout(Duration::from_secs(5));
}

// `-u`: the BSD cat of macOS otherwise holds its output until the end.
const ECHO_SCRIPT: &str =
    "stty raw -echo; printf '\\033[?2004h'; printf READY; cat -uv | tee {LOG}";
const TEXT: &str = "hello task";

fn block_writer(session: &Arc<Session>) {
    let session = session.clone();
    std::thread::spawn(move || {
        let _ = session.queue_native_blocking(
            NativeInput::Paste {
                text: "a".repeat(200_000),
            },
            || true,
            Duration::from_secs(5),
        );
    });
    thread::sleep(Duration::from_millis(60));
}

#[test]
fn paste_and_one_enter_when_the_text_appears() {
    let spawned = spawn_script(ECHO_SCRIPT, 60, 10);
    let timing = timing();
    wait_screen(&spawned.session, "READY");
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing);
    assert_eq!(result(rx), TypeBrief::Sent);
    wait_log(&spawned.log, "^M");
    thread::sleep(Duration::from_millis(100));
    let log = log_text(&spawned.log);
    assert_eq!(log.matches("^[[200~").count(), 1, "{log:?}");
    assert_eq!(log.matches("^M").count(), 1, "one Enter: {log:?}");
    assert!(log.contains("hello task"), "{log:?}");
    stop(&spawned);
}

#[test]
fn without_mode_2004_it_is_not_ready_and_writes_nothing() {
    let spawned = spawn_script("stty raw -echo; printf READY; cat -uv > {LOG}", 60, 10);
    wait_screen(&spawned.session, "READY");
    let timing = Timing {
        ready_limit: Duration::from_millis(200),
        ..timing()
    };
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing);
    assert_eq!(result(rx), TypeBrief::Timeout);
    thread::sleep(Duration::from_millis(50));
    let log = log_text(&spawned.log);
    assert!(!log.contains("^[[200~") && !log.contains("^M"), "{log:?}");
    stop(&spawned);
}

#[test]
fn a_question_before_the_paste_gets_no_byte() {
    let spawned = spawn_script(
        "stty raw -echo; printf '\\033[?2004h'; printf 'Trust this folder? (y/n) '; \
         cat -uv > {LOG}",
        60,
        10,
    );
    wait_screen(&spawned.session, "Trust");
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    assert_eq!(result(rx), TypeBrief::Trust);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(log_text(&spawned.log), "", "no byte at all");
    stop(&spawned);
}

#[test]
fn a_question_after_the_paste_gets_no_enter() {
    let n = 6 + TEXT.len() + 6;
    let script = format!(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; \
         dd bs=1 count={n} of=pf 2>/dev/null; \
         printf '\\nLog in? (y/n) '; \
         cat -uv pf | tee {{LOG}}; cat -uv | tee -a {{LOG}}"
    );
    let spawned = spawn_script(&script, 60, 10);
    wait_screen(&spawned.session, "READY");
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    assert_eq!(result(rx), TypeBrief::AfterPrompt("sign_in"));
    wait_log(&spawned.log, "^[[201~");
    thread::sleep(Duration::from_millis(100));
    let log = log_text(&spawned.log);
    assert!(log.contains("^[[200~"), "{log:?}");
    assert!(!log.contains("^M"), "no Enter after the question: {log:?}");
    stop(&spawned);
}

#[test]
fn a_task_that_mentions_login_and_trust_is_sent() {
    let text = "fix the login page and trust it";
    let spawned = spawn_script(ECHO_SCRIPT, 60, 10);
    wait_screen(&spawned.session, "READY");
    let rx = run_brief(spawned.session.clone(), text, || true, timing());
    assert_eq!(result(rx), TypeBrief::Sent);
    wait_log(&spawned.log, "^M");
    thread::sleep(Duration::from_millis(100));
    let log = log_text(&spawned.log);
    assert_eq!(log.matches("^M").count(), 1, "one Enter: {log:?}");
    stop(&spawned);
}

#[test]
fn a_real_question_after_a_task_that_mentions_login_gets_no_enter() {
    let text = "fix the login page and trust it";
    let n = 6 + text.len() + 6;
    let script = format!(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; \
         dd bs=1 count={n} of=pf 2>/dev/null; \
         printf '\\nLog in? (y/n) '; \
         cat -uv pf | tee {{LOG}}; cat -uv | tee -a {{LOG}}"
    );
    let spawned = spawn_script(&script, 60, 10);
    wait_screen(&spawned.session, "READY");
    let rx = run_brief(spawned.session.clone(), text, || true, timing());
    assert_eq!(result(rx), TypeBrief::AfterPrompt("sign_in"));
    wait_log(&spawned.log, "^[[201~");
    thread::sleep(Duration::from_millis(100));
    let log = log_text(&spawned.log);
    assert!(log.contains("^[[200~"), "{log:?}");
    assert!(!log.contains("^M"), "no Enter after the question: {log:?}");
    stop(&spawned);
}

#[test]
fn text_not_echoed_ends_pasted_without_enter() {
    let spawned = spawn_script(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; cat -uv > {LOG}",
        60,
        10,
    );
    wait_screen(&spawned.session, "READY");
    let timing = Timing {
        proof_limit: Duration::from_millis(200),
        ..timing()
    };
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing);
    assert_eq!(result(rx), TypeBrief::Pasted);
    wait_log(&spawned.log, "^[[201~");
    assert!(!log_text(&spawned.log).contains("^M"));
    stop(&spawned);
}

#[test]
fn a_key_before_the_paste_stops_the_paste() {
    let spawned = spawn_script(ECHO_SCRIPT, 60, 10);
    wait_screen(&spawned.session, "READY");
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    block_on(spawned.session.write(vec![b'x'])).unwrap();
    assert_eq!(result(rx), TypeBrief::Typed);
    wait_log(&spawned.log, "x");
    thread::sleep(Duration::from_millis(100));
    let log = log_text(&spawned.log);
    assert!(!log.contains("^[[200~") && !log.contains("^M"), "{log:?}");
    stop(&spawned);
}

#[test]
fn a_key_between_paste_and_enter_stops_the_enter() {
    let n = 6 + TEXT.len() + 6;
    let script = format!(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; \
         dd bs=1 count={n} of=pf 2>/dev/null; sleep 0.2; \
         cat -uv pf | tee {{LOG}}; cat -uv | tee -a {{LOG}}"
    );
    let spawned = spawn_script(&script, 60, 10);
    wait_screen(&spawned.session, "READY");
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    let pf = spawned._dir.path().join("pf");
    let deadline = Instant::now() + Duration::from_secs(3);
    while fs::read(&pf).map_or(true, |bytes| bytes.len() < n) {
        assert!(Instant::now() < deadline, "paste never reached the script");
        thread::sleep(Duration::from_millis(5));
    }
    block_on(spawned.session.write(vec![b'x'])).unwrap();
    assert_eq!(result(rx), TypeBrief::Pasted);
    wait_log(&spawned.log, "^[[201~");
    thread::sleep(Duration::from_millis(100));
    let log = log_text(&spawned.log);
    assert!(log.contains("^[[200~"), "{log:?}");
    assert!(!log.contains("^M"), "no Enter after the key: {log:?}");
    stop(&spawned);
}

#[test]
fn a_key_after_the_last_check_drops_the_enter_and_answers_pasted() {
    let n = 6 + TEXT.len() + 6;
    let script = format!(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; \
         dd bs=1 count={n} of=pf 2>/dev/null; sleep 0.3; \
         printf 'hello task'; sleep 0.8; \
         cat -uv pf | tee {{LOG}}; cat -uv | tee -a {{LOG}}"
    );
    let spawned = spawn_script(&script, 60, 10);
    wait_screen(&spawned.session, "READY");
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    let pf = spawned._dir.path().join("pf");
    let deadline = Instant::now() + Duration::from_secs(3);
    while fs::read(&pf).map_or(true, |bytes| bytes.len() < n) {
        assert!(Instant::now() < deadline, "paste never reached the script");
        thread::sleep(Duration::from_millis(5));
    }
    block_writer(&spawned.session);
    wait_screen(&spawned.session, TEXT);
    thread::sleep(Duration::from_millis(120));
    block_on(spawned.session.write(vec![b'x'])).unwrap();
    assert_eq!(result(rx), TypeBrief::Pasted);
    wait_log(&spawned.log, "^[[201~");
    thread::sleep(Duration::from_millis(100));
    let log = log_text(&spawned.log);
    assert!(
        !log.contains("^M"),
        "no Enter after the key: {:?}",
        end_of(&log)
    );
    assert!(
        log.contains("^[[200~hello task^[[201~"),
        "{:?}",
        end_of(&log)
    );
    stop(&spawned);
}

#[test]
fn the_mode_going_off_after_the_last_check_writes_no_own_paste() {
    let spawned = spawn_script(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; sleep 0.8; \
         printf '\\033[?2004l'; cat -uv > {LOG}",
        60,
        10,
    );
    wait_screen(&spawned.session, "READY");
    block_writer(&spawned.session);
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    assert_eq!(result(rx), TypeBrief::NotReady);
    wait_log(&spawned.log, "^[[201~");
    thread::sleep(Duration::from_millis(100));
    let log = log_text(&spawned.log);
    assert!(
        !log.contains(TEXT),
        "Tyller wrote no byte of its own paste: {:?}",
        end_of(&log)
    );
    stop(&spawned);
}

#[test]
fn a_focus_or_wheel_report_does_not_stop_the_paste() {
    let spawned = spawn_script(ECHO_SCRIPT, 60, 10);
    wait_screen(&spawned.session, "READY");
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    block_on(async {
        spawned
            .session
            .write_native(NativeInput::Focus { focused: true })
            .await
            .unwrap();
        spawned.session.write(b"\x1b[I".to_vec()).await.unwrap();
        spawned
            .session
            .write(b"\x1b[<64;1;1M".to_vec())
            .await
            .unwrap();
    });
    assert_eq!(result(rx), TypeBrief::Sent);
    wait_log(&spawned.log, "^M");
    assert_eq!(log_text(&spawned.log).matches("^M").count(), 1);
    stop(&spawned);
}

#[test]
fn still_false_in_the_middle_stops_with_no_enter() {
    let n = 6 + TEXT.len() + 6;
    let script = format!(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; \
         dd bs=1 count={n} of=pf 2>/dev/null; sleep 0.2; \
         cat -uv pf | tee {{LOG}}; cat -uv | tee -a {{LOG}}"
    );
    let spawned = spawn_script(&script, 60, 10);
    wait_screen(&spawned.session, "READY");
    let still = Arc::new(AtomicBool::new(true));
    let stop_flag = still.clone();
    let rx = run_brief(
        spawned.session.clone(),
        TEXT,
        move || still.load(Ordering::SeqCst),
        Timing {
            proof_limit: Duration::from_secs(2),
            ..timing()
        },
    );
    let path = spawned._dir.path().join("pf");
    let deadline = Instant::now() + Duration::from_secs(3);
    while fs::read(&path).map_or(true, |bytes| bytes.len() < n) {
        assert!(Instant::now() < deadline, "paste never reached the script");
        thread::sleep(Duration::from_millis(5));
    }
    stop_flag.store(false, Ordering::SeqCst);
    assert_eq!(result(rx), TypeBrief::Stopped);
    wait_log(&spawned.log, "^[[201~");
    thread::sleep(Duration::from_millis(100));
    assert!(!log_text(&spawned.log).contains("^M"));
    stop(&spawned);
}

#[test]
fn a_task_shown_as_a_paste_label_does_not_hide_a_question() {
    for (text, question) in [
        ("fix the login page", "Login required, press Enter"),
        ("fix trust checks", "Do you trust this folder?"),
    ] {
        let n = 6 + text.len() + 6;
        let script = format!(
            "stty raw -echo; printf '\\033[?2004h'; printf READY; \
             dd bs=1 count={n} of=pf 2>/dev/null; \
             printf '[Pasted text #1 +8 lines]\\n{question}'; \
             cat -uv pf | tee {{LOG}}; cat -uv | tee -a {{LOG}}"
        );
        let spawned = spawn_script(&script, 60, 10);
        wait_screen(&spawned.session, "READY");
        let rx = run_brief(spawned.session.clone(), text, || true, timing());
        assert!(matches!(result(rx), TypeBrief::AfterPrompt(_)), "{text}");
        wait_log(&spawned.log, "^[[201~");
        thread::sleep(Duration::from_millis(100));
        let log = log_text(&spawned.log);
        assert!(log.contains("^[[200~"), "{log:?}");
        assert!(!log.contains("^M"), "no Enter after the question: {log:?}");
        stop(&spawned);
    }
}

#[test]
fn a_program_that_reads_nothing_ends_the_wait_and_no_enter_follows() {
    let text: &'static str = Box::leak("a".repeat(16000).into_boxed_str());
    let spawned = spawn_script(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; sleep 0.7; cat -uv > {LOG}",
        60,
        10,
    );
    wait_screen(&spawned.session, "READY");
    let timing = Timing {
        queue_limit: Duration::from_millis(150),
        ..timing()
    };
    let rx = run_brief(spawned.session.clone(), text, || true, timing);
    let started = Instant::now();
    assert_eq!(result(rx), TypeBrief::Pasted);
    assert!(started.elapsed() < Duration::from_secs(1));
    thread::sleep(Duration::from_millis(900));
    let log = log_text(&spawned.log);
    assert!(
        log.contains("a"),
        "the paste arrived after the program read: {:?}",
        end_of(&log)
    );
    assert!(
        !log.contains("^M"),
        "no Enter after the wait gave up: {:?}",
        end_of(&log)
    );
    stop(&spawned);
}

#[test]
fn still_false_during_a_blocked_write_stops_the_wait() {
    let text: &'static str = Box::leak("a".repeat(16000).into_boxed_str());
    let spawned = spawn_script(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; sleep 0.7; cat -uv > {LOG}",
        60,
        10,
    );
    wait_screen(&spawned.session, "READY");
    let still = Arc::new(AtomicBool::new(true));
    let stop_flag = still.clone();
    let rx = run_brief(
        spawned.session.clone(),
        text,
        move || still.load(Ordering::SeqCst),
        Timing {
            queue_limit: Duration::from_secs(5),
            ..timing()
        },
    );
    thread::sleep(Duration::from_millis(180));
    stop_flag.store(false, Ordering::SeqCst);
    assert_eq!(result(rx), TypeBrief::Stopped);
    thread::sleep(Duration::from_millis(900));
    assert!(
        !log_text(&spawned.log).contains("^M"),
        "no Enter after the stop"
    );
    stop(&spawned);
}

#[test]
fn a_stopped_process_ends_the_thread() {
    let spawned = spawn_script(
        "stty raw -echo; printf '\\033[?2004h'; printf READY; cat -uv > {LOG}",
        60,
        10,
    );
    wait_screen(&spawned.session, "READY");
    let session = spawned.session.clone();
    let still_session = session.clone();
    let rx = run_brief(
        session.clone(),
        TEXT,
        move || !still_session.exited.load(Ordering::Acquire),
        Timing {
            proof_limit: Duration::from_secs(30),
            ..timing()
        },
    );
    wait_log(&spawned.log, "^[[201~");
    let _ = session.killer.lock().unwrap().kill();
    assert_eq!(result(rx), TypeBrief::Stopped);
    stop(&spawned);
}

#[test]
fn a_terminal_detected_as_freebuff_gets_no_byte() {
    // Nothing in the process list says Freebuff; only the detection does.
    let spawned = spawn_script(ECHO_SCRIPT, 60, 10);
    wait_screen(&spawned.session, "READY");
    let link = &spawned.session.link;
    assert!(link.arm());
    let run = link.watch_freebuff(1).unwrap();
    assert!(spawned.session.runs_freebuff());
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    assert_eq!(result(rx), TypeBrief::Stopped);
    // Looking at its silence, and calling it quiet, writes nothing either.
    let _ = link.look_for_quiet(run, crate::modules::agent_state::now_ms() + 100_000);
    assert!(link.quiet_since().is_some());
    thread::sleep(Duration::from_millis(100));
    assert_eq!(log_text(&spawned.log), "");
    stop(&spawned);
}

#[test]
fn unsupported_vt_does_not_type_or_guess_a_prompt() {
    let spawned = spawn_terminal(ECHO_SCRIPT, 60, 10, false);
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing());
    assert_eq!(result(rx), TypeBrief::NotReady);
    assert_eq!(log_text(&spawned.log), "");
    stop(&spawned);
}
