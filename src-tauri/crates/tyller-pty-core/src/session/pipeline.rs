use super::*;
use std::io::{Read, Write};
use std::thread;
use std::time::{Duration, Instant};

use crate::agent_detect::{AgentDetector, Signal, Transition};
use crate::da_filter::DaFilter;
use portable_pty::{native_pty_system, Child};

const READ_BUF: usize = 16 * 1024;
const EXIT_ACK_TIMEOUT: Duration = Duration::from_secs(30);
/// Writes queued ahead of the writer thread; a full queue applies async
/// backpressure to `pty_write` instead of growing without bound.
const INPUT_QUEUE: usize = 64;
// Three small threads per PTY: keep their stacks small. The reader calls
// Tauri's event emit, so it keeps a little more than the others.
const READER_STACK: usize = 256 * 1024;
const WRITER_STACK: usize = 128 * 1024;
const WAITER_STACK: usize = 256 * 1024;

struct ChildKillGuard {
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
}

impl ChildKillGuard {
    fn new(killer: Box<dyn ChildKiller + Send + Sync>) -> Self {
        Self {
            killer: Some(killer),
        }
    }

    fn disarm(&mut self) {
        self.killer = None;
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        if let Some(mut k) = self.killer.take() {
            let _ = k.kill();
        }
    }
}

/// A terminal's pieces, from this machine's PTY or a server's
/// (`remote.rs`), run by the same pipeline.
pub struct Parts {
    pub master: Box<dyn MasterPty + Send>,
    pub child: Box<dyn Child + Send + Sync>,
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub shell_program: String,
    /// What only this machine's PTY has; `None` for a server's.
    pub native: Option<Native>,
    /// The shell outlives this view: it belongs to the terminal host, so
    /// letting go detaches instead of ending it. A server's terminal and a
    /// local one are ours to end.
    pub hosted: bool,
}

pub struct Native {
    #[cfg(unix)]
    reader_control: Arc<crate::unix_reader::ReaderControl>,
}

/// A terminal with no resume line: what the tests and every pane that starts
/// a fresh shell use.
pub fn spawn_with(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
) -> Result<Arc<Session>, String> {
    spawn_with_resume(host, size, build_command, None)
}

pub fn spawn_with_resume(
    host: Host,
    size: PtySize,
    build_command: impl FnOnce() -> Result<CommandBuilder, String>,
    resume: Option<ResumeLine>,
) -> Result<Arc<Session>, String> {
    #[cfg(windows)]
    let _spawn_guard = lock_lifecycle(&CONPTY_LIFECYCLE_LOCK);

    let pty_system = native_pty_system();
    let pair = pty_system.openpty(size).map_err(|e| e.to_string())?;

    let mut cmd = build_command()?;
    let shell_program = crate::shell_init::launched_shell(&mut cmd);
    let child = pair.slave.spawn_command(cmd).map_err(|e| e.to_string())?;
    drop(pair.slave);

    // Kill the child if any of the pipe setup below fails so the spawned shell
    // can't outlive an aborted pty_open.
    let mut guard = ChildKillGuard::new(child.clone_killer());
    #[cfg(windows)]
    let reader: Box<dyn Read + Send> = pair.master.try_clone_reader().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let (reader, reader_control) =
        crate::unix_reader::UnixPtyReader::new(pair.master.as_ref()).map_err(|e| e.to_string())?;
    let writer = pair.master.take_writer().map_err(|e| e.to_string())?;
    guard.disarm();

    run(
        host,
        size,
        resume,
        Parts {
            master: pair.master,
            child,
            #[cfg(windows)]
            reader,
            #[cfg(unix)]
            reader: Box::new(reader),
            writer,
            shell_program,
            native: Some(Native {
                #[cfg(unix)]
                reader_control,
            }),
            hosted: false,
        },
    )
}

/// Runs a terminal's pieces: the output queue and replay, and the writer,
/// reader and waiter threads.
pub fn run(
    host: Host,
    size: PtySize,
    resume: Option<ResumeLine>,
    parts: Parts,
) -> Result<Arc<Session>, String> {
    let Host {
        id,
        token,
        owner,
        sink,
        class,
        events,
        pane_id,
        link,
        facts,
        colors,
    } = host;
    let Parts {
        master,
        mut child,
        mut reader,
        mut writer,
        shell_program,
        native,
        hosted,
    } = parts;
    let killer = child.clone_killer();
    #[cfg(unix)]
    let reader_control = native.as_ref().map(|n| n.reader_control.clone());
    let shell_pid = child.process_id().unwrap_or(0);

    #[cfg(windows)]
    let job = match child.process_id().filter(|_| native.is_some()) {
        Some(pid) => match crate::job::ProcessJob::create_for(pid) {
            Ok(j) => Some(j),
            Err(e) => {
                log::warn!("pty job-object setup failed for pid={pid}: {e}");
                None
            }
        },
        None => None,
    };

    let finished = Arc::new(AtomicBool::new(false));
    let output = Arc::new(OutputQueue::new(Some(sink.wake())));
    let (input, mut input_rx) = mpsc::channel::<InputMessage>(INPUT_QUEUE);
    let mut resume = resume;
    let color_state = Arc::new(ColorState::new(colors));

    sink.register(id, owner.clone(), output.clone(), class);
    // Until the threads below exist, a failure must not leave the hub holding
    // a queue nobody will ever drain.
    let registration = Registration {
        sink: sink.clone(),
        id,
        armed: true,
    };

    let (replay_watch, _replay_watch_rx) = watch::channel(0u64);
    let exit_code = Arc::new(Mutex::new(None));
    let session = Arc::new(Session {
        #[cfg(unix)]
        reader_control: reader_control.clone(),
        #[cfg(windows)]
        _job: job,
        shell_pid,
        shell_program,
        pane_id,
        link: link.clone(),
        facts: facts.clone(),
        attachment: RwLock::new(Attachment::new(owner.clone(), token)),
        replay: Arc::new(Mutex::new(ReplayLog::new(size.cols, size.rows))),
        replay_watch: replay_watch.clone(),
        exit_code: exit_code.clone(),
        killer: Mutex::new(killer),
        hosted,
        detached: AtomicBool::new(false),
        input: input.clone(),
        master: Arc::new(Mutex::new(Some(master))),
        output: output.clone(),
        colors: color_state.clone(),
        finished: finished.clone(),
    });

    // The writer thread owns the PTY input: one ordered queue for keystrokes,
    // pastes and terminal replies, with no per-write task or lock.
    let spawn_error =
        |what: &str, e: std::io::Error| format!("could not start PTY {what} thread: {e}");
    thread::Builder::new()
        .name("tyller-pty-writer".into())
        .stack_size(WRITER_STACK)
        .spawn(move || {
            while let Some(message) = input_rx.blocking_recv() {
                let result = writer.write_all(&message.bytes).map_err(|e| {
                    log::debug!("pty write failed: {e}");
                    e.to_string()
                });
                if let Some(done) = message.done {
                    let _ = done.send(result);
                }
            }
        })
        .map_err(|e| spawn_error("writer", e))?;

    let spawn_at = Instant::now();
    let output_r = output.clone();
    let replay_r = session.replay.clone();
    let replay_watch_r = replay_watch.clone();
    let facts_r = facts.clone();
    let events_r = events.clone();
    let reader_thread = thread::Builder::new()
        .name("tyller-pty-reader".into())
        .stack_size(READER_STACK)
        .spawn(move || {
            let mut buf = [0u8; READ_BUF];
            // Reused for every filtered read: no per-chunk allocation.
            let mut filtered: Vec<u8> = Vec::with_capacity(READ_BUF);
            let mut da_filter = DaFilter::with_colors(color_state);
            let mut agent_detect = AgentDetector::with_link(link).with_facts(
                facts_r.clone(),
                {
                    let events = events_r.clone();
                    Arc::new(move || events.facts_changed())
                },
            );
            let mut first_byte = false;
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        if output_r.is_closed() {
                            #[cfg(windows)]
                            continue;
                            #[cfg(not(windows))]
                            break;
                        }
                        if !first_byte {
                            first_byte = true;
                            log::debug!(
                                "pty first byte after {}ms",
                                spawn_at.elapsed().as_millis()
                            );
                        }
                        let read = &buf[..n];
                        agent_detect.process(read, |event| match event {
                            Signal::Transition(t) => {
                                if matches!(t, Transition::Exited) {
                                    events_r.agent_exited(id);
                                }
                                if facts_r.apply_transition(&t) {
                                    events_r.facts_changed();
                                }
                                events_r.signal(t.into_signal(id));
                            }
                            Signal::Notification(n) => events_r.notify(n.into_event(id)),
                            Signal::Prompt => {
                                // The shell can take input now, so a restored
                                // pane's resume command goes in exactly once.
                                if let Some(resume) = resume.take() {
                                    let mut bytes = resume.line.into_bytes();
                                    bytes.push(b'\n');
                                    let sent = input
                                        .try_send(InputMessage {
                                            bytes,
                                            done: None,
                                        })
                                        .is_ok();
                                    if !sent {
                                        log::debug!("resume line dropped: input queue is full");
                                    }
                                    forget_after_send(sent, &*resume.written);
                                }
                            }
                        });
                        let chunk: &[u8] = if da_filter.passes_through(read) {
                            read
                        } else {
                            filtered.clear();
                            da_filter.process(read, &mut filtered, |reply| {
                                // Replies share the ordered input queue; a full
                                // queue drops one rather than stalling output.
                                if input
                                    .try_send(InputMessage {
                                        bytes: reply.to_vec(),
                                        done: None,
                                    })
                                    .is_err()
                                {
                                    log::debug!("pty terminal reply dropped: input queue is full");
                                }
                            });
                            &filtered
                        };
                        if chunk.is_empty() {
                            continue;
                        }
                        let seq = replay_r.lock().unwrap().push_output(chunk);
                        if let Ok(seq) = seq {
                            let _ = replay_watch_r.send(seq);
                        }
                        if !output_r.push(chunk) {
                            #[cfg(windows)]
                            continue;
                            #[cfg(not(windows))]
                            break;
                        }
                    }
                    Err(e) => {
                        #[cfg(unix)]
                        {
                            output_r.fail_reading();
                            log::error!("pty reader failed: {e}");
                        }
                        #[cfg(windows)]
                        log::debug!("pty reader ended: {e}");
                        break;
                    }
                }
            }
            agent_detect.finish(|event| {
                if let Signal::Transition(t) = event {
                    if facts_r.apply_transition(&t) {
                        events_r.facts_changed();
                    }
                    events_r.signal(t.into_signal(id));
                }
            });
            output_r.finish_reading();
        })
        .map_err(|e| spawn_error("reader", e))?;

    let output_e = output;
    let finished_w = finished;
    let events_w = events.clone();
    let replay_e = session.replay.clone();
    let replay_watch_e = replay_watch.clone();
    let exit_code_e = exit_code.clone();
    #[cfg(windows)]
    let master_e = session.master.clone();
    thread::Builder::new()
        .name("tyller-pty-waiter".into())
        .stack_size(WAITER_STACK)
        .spawn(move || {
            let code = match child.wait() {
                Ok(status) => status.exit_code() as i32,
                Err(e) => {
                    log::warn!("pty child wait failed: {e}");
                    -1
                }
            };
            // Arm before ConPTY close and the join: both can depend on credit.
            output_e.begin_exit(EXIT_ACK_TIMEOUT);
            #[cfg(unix)]
            if let Some(control) = &reader_control {
                control.finish();
            }
            #[cfg(windows)]
            {
                // Closing ConPTY can emit a final frame. Keep the reader alive until EOF.
                let master = master_e.lock().unwrap().take();
                if native.is_some() {
                    close_pseudoconsole(&output_e, &CONPTY_LIFECYCLE_LOCK, move || drop(master));
                } else {
                    drop(master);
                }
            }
            if let Err(e) = reader_thread.join() {
                log::error!("pty reader thread panicked: {e:?}");
                output_e.fail_reading();
                output_e.finish_reading();
            }
            // The hub sends the exit frame once the reader drained and every
            // data frame was acknowledged (or the drain deadline passed).
            output_e.set_exit_code(code);
            output_e.wait_finished();
            *exit_code_e.lock().unwrap() = Some(code);
            finished_w.store(true, Ordering::Release);
            // The final value is a wake-up even when the sequence is unchanged.
            let seq = replay_e.lock().unwrap().sequence();
            let _ = replay_watch_e.send(seq);
            events_w.reaped(id);
        })
        .map_err(|e| spawn_error("waiter", e))?;

    registration.disarm();
    Ok(session)
}

/// Unregisters a PTY from the hub unless the spawn completed.
struct Registration {
    sink: Arc<dyn PtySink>,
    id: u32,
    armed: bool,
}

impl Registration {
    fn disarm(mut self) {
        self.armed = false;
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        if self.armed {
            self.sink.unregister(self.id);
        }
    }
}
