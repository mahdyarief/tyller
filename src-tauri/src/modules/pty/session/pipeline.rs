use super::super::agent_detect::{AgentDetector, Signal};
use super::super::hub::Command;
#[cfg(unix)]
use super::app_host::look_for_agent;
use super::*;
use crate::modules::agent_state;
use std::thread;
use std::time::{Duration, Instant};
use tyller_pty_core::da_filter::DaFilter;

const READ_BUF: usize = 16 * 1024;
const EXIT_ACK_TIMEOUT: Duration = Duration::from_secs(30);
/// Writes queued ahead of the writer thread; a full queue applies async
/// backpressure to `pty_write` instead of growing without bound.
const INPUT_QUEUE: usize = 64;
// Three small threads per PTY: keep their stacks small. The reader calls
// Tauri's event emit, so it keeps a little more than the others.
const READER_STACK: usize = 256 * 1024;
const WRITER_STACK: usize = 128 * 1024;
pub(super) const WAITER_STACK: usize = 256 * 1024;

pub(super) struct ChildKillGuard {
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
}

impl ChildKillGuard {
    pub(super) fn new(killer: Box<dyn ChildKiller + Send + Sync>) -> Self {
        Self {
            killer: Some(killer),
        }
    }

    pub(super) fn disarm(&mut self) {
        self.killer = None;
    }

    fn kill(&mut self) {
        if let Some(mut k) = self.killer.take() {
            let _ = k.kill();
        }
    }
}

impl Drop for ChildKillGuard {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Runs a terminal's pieces: the output queue, and the writer, reader and
/// waiter threads.
pub(in crate::modules::pty) fn run(
    host: Host,
    parts: Parts,
    resume: Option<ResumeLine>,
) -> Result<Arc<Session>, String> {
    run_filtered(host, parts, resume, None)
}

/// Keep only the suffix that could complete a match on the next PTY read.
/// shortcut: such a suffix (often one character) shows with the next output;
/// add a flush timer if an agent leaves its last frame on one.
pub(super) struct OutputRedaction {
    identity: Vec<u8>,
    pending: Vec<u8>,
    visible: Vec<u8>,
}

impl OutputRedaction {
    pub(super) fn new(identity: &[u8]) -> Self {
        debug_assert!(!identity.is_empty());
        Self {
            identity: identity.to_vec(),
            pending: Vec::new(),
            visible: Vec::new(),
        }
    }

    fn filter(&mut self, bytes: &[u8], eof: bool) -> &[u8] {
        self.pending.extend_from_slice(bytes);
        self.visible.clear();
        let mut end = 0;
        while end < self.pending.len() {
            let rest = &self.pending[end..];
            if rest.starts_with(&self.identity) {
                self.visible.extend_from_slice(b"[redacted]");
                end += self.identity.len();
            } else if !eof && self.identity.starts_with(rest) {
                break;
            } else {
                self.visible.push(rest[0]);
                end += 1;
            }
        }
        self.pending.drain(..end);
        &self.visible
    }
}

pub(super) fn run_filtered(
    host: Host,
    parts: Parts,
    resume: Option<ResumeLine>,
    mut redaction: Option<OutputRedaction>,
) -> Result<Arc<Session>, String> {
    let Host {
        id,
        owner,
        hub,
        class,
        signal,
        notify,
        cwd,
        local_host,
        pane_id,
        link,
        close_agent,
        commit_open,
        reap,
        colors,
        #[cfg(feature = "native-vt")]
        native,
        agent_exited,
    } = host;
    let Parts {
        master,
        mut child,
        mut replay_bytes,
        mut reader,
        mut writer,
        shell_program,
        #[cfg(unix)]
        reader_control,
        hosted,
    } = parts;
    // Kill the child if any of the setup below fails so the spawned shell
    // can't outlive an aborted pty_open. A hosted shell is not ours to kill
    // here: dropping its child detaches it (`hosted_session::RemoteChild`).
    let mut guard = ChildKillGuard {
        killer: (!hosted).then(|| child.clone_killer()),
    };
    let killer = child.clone_killer();
    let shell_pid = child.process_id().unwrap_or(0);

    #[cfg(windows)]
    let job = match child.process_id() {
        Some(pid) => match crate::modules::proc::job::ProcessJob::create_for(pid) {
            Ok(j) => Some(j),
            Err(e) => {
                log::warn!("pty job-object setup failed for pid={pid}: {e}");
                None
            }
        },
        None => None,
    };

    let finished = Arc::new(AtomicBool::new(false));
    let exited = Arc::new(AtomicBool::new(false));
    let output = Arc::new(OutputQueue::new(Some(hub.wake())));
    let killer = Arc::new(Mutex::new(killer));
    #[cfg(feature = "native-vt")]
    let native = native.map(|native| {
        output.enable_native();
        Arc::new(NativePane {
            id,
            model: Mutex::new(Some(native)),
            output: output.clone(),
            killer: killer.clone(),
            #[cfg(unix)]
            reader_control: reader_control.clone(),
        })
    });
    let (input, mut input_rx) = mpsc::channel::<InputMessage>(INPUT_QUEUE);
    let replies = Arc::new(Replies::new(input.clone()));
    let (touched, _) = watch::channel(false);
    let color_state = Arc::new(ColorState::new(colors.map(Into::into)));

    hub.submit(Command::Register {
        id,
        label: owner.clone(),
        queue: output.clone(),
        class,
    });
    // Until the threads below exist, a failure must not leave the hub holding
    // a queue nobody will ever drain.
    let registration = Registration {
        hub: hub.clone(),
        id,
        armed: true,
    };

    static NEXT_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let resume = Arc::new(Mutex::new(ResumeSlot {
        line: resume,
        prompted: false,
    }));
    let session = Arc::new(Session {
        generation: NEXT_GENERATION.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        #[cfg(unix)]
        reader_control: reader_control.clone(),
        #[cfg(windows)]
        _job: job,
        shell_pid,
        shell_program,
        hosted,
        pane_id,
        link: link.clone(),
        close_agent: close_agent.clone(),
        owner,
        killer,
        input: input.clone(),
        replies: replies.clone(),
        touched,
        typed_at: Default::default(),
        line: Default::default(),
        submitted: watch::channel((0, 0)).0,
        master: Arc::new(Mutex::new(Some(master))),
        output: output.clone(),
        colors: color_state.clone(),
        #[cfg(feature = "native-vt")]
        native: native.clone(),
        finished: finished.clone(),
        exited: exited.clone(),
        is_agent: AtomicBool::new(false),
        cwd: Arc::default(),
        resume: resume.clone(),
    });

    // The writer thread owns the PTY input: one ordered queue for keystrokes,
    // pastes and terminal replies, with no per-write task or lock.
    let spawn_error =
        |what: &str, e: std::io::Error| format!("could not start PTY {what} thread: {e}");
    #[cfg(feature = "native-vt")]
    let native_writer = native.clone();
    thread::Builder::new()
        .name("tyller-pty-writer".into())
        .stack_size(WRITER_STACK)
        .spawn(move || {
            while let Some(message) = input_rx.blocking_recv() {
                message.deliver(
                    &mut writer,
                    #[cfg(feature = "native-vt")]
                    native_writer.as_deref(),
                );
            }
        })
        .map_err(|e| {
            guard.kill();
            spawn_error("writer", e)
        })?;

    let spawn_at = Instant::now();
    let output_r = output.clone();
    let input_r = input;
    let resume_r = session.resume.clone();
    let recorded = session.cwd.clone();
    let agent_exited_r = agent_exited.clone();
    #[cfg(unix)]
    let master_r = session.master.clone();
    let (start_reader, reader_start) = std::sync::mpsc::channel();
    let reader_thread = thread::Builder::new()
        .name("tyller-pty-reader".into())
        .stack_size(READER_STACK)
        .spawn(move || {
            if reader_start.recv().is_err() {
                output_r.finish_reading();
                return;
            }
            let mut buf = [0u8; READ_BUF];
            // Reused for every filtered read: no per-chunk allocation.
            let mut filtered: Vec<u8> = Vec::with_capacity(READ_BUF);
            let mut da_filter = DaFilter::with_colors(color_state);
            let link_r = link.clone();
            let mut agent_detect = AgentDetector::with_link(link).with_local_host(local_host);
            let mut first_byte = false;
            loop {
                match reader.read(&mut buf) {
                    Ok(n) => {
                        if n == 0 && (redaction.is_none() || output_r.is_closed()) {
                            break;
                        }
                        if output_r.is_closed() {
                            #[cfg(windows)]
                            continue;
                            #[cfg(not(windows))]
                            break;
                        }
                        // Reader drains the attach snapshot before receiving any
                        // live event. Restore parser state but never send its answers.
                        let replay = replay_bytes != 0;
                        if replay {
                            replay_bytes -= n;
                        }
                        let read = match redaction.as_mut() {
                            Some(filter) => filter.filter(&buf[..n], n == 0),
                            None => &buf[..n],
                        };
                        if read.is_empty() {
                            if n == 0 {
                                break;
                            }
                            continue;
                        }
                        if !first_byte {
                            first_byte = true;
                            log::debug!(
                                "pty first byte after {}ms",
                                spawn_at.elapsed().as_millis()
                            );
                        }
                        if link_r.note_output(agent_state::now_ms()) {
                            signal(Transition::Output);
                        }
                        let mut moved = None;
                        agent_detect.process(read, |event| match event {
                            Signal::Cwd(path) => moved = Some(path),
                            Signal::Transition(t) => {
                                if matches!(t, Transition::Exited) {
                                    agent_exited_r(id);
                                }
                                signal(t);
                            }
                            Signal::Notification(n) => notify(n.into_event(id)),
                            Signal::UnnamedCommand(command) => {
                                #[cfg(unix)]
                                look_for_agent(&master_r, &link_r, command, &signal, |_| true);
                                #[cfg(not(unix))]
                                let _ = command;
                            }
                            Signal::Prompt if replay => {}
                            Signal::Prompt => {
                                replies.prompt();
                                let line = {
                                    let mut slot = resume_r.lock().unwrap();
                                    slot.prompted = true;
                                    slot.line.take()
                                };
                                if let Some(resume) = line {
                                    type_resume(&input_r, resume);
                                }
                            }
                        });
                        // The last report of a read wins, and only a new folder
                        // reaches the workspace.
                        if let Some(path) = moved {
                            let same = recorded.lock().unwrap().as_ref() == Some(&path);
                            if !same && cwd(&path) {
                                *recorded.lock().unwrap() = Some(path);
                            }
                        }
                        #[cfg(feature = "native-vt")]
                        if let Some(native) = &native {
                            let _ = native.run("parse output", |model| {
                                let answer = model.feed(read, &output_r);
                                if !replay {
                                    replies.queue(answer);
                                }
                                Ok(())
                            });
                            if n == 0 {
                                break;
                            }
                            continue;
                        }
                        let chunk: &[u8] = if da_filter.passes_through(read) {
                            read
                        } else {
                            filtered.clear();
                            da_filter.process(read, &mut filtered, |reply| {
                                // Replies share the ordered input queue; a full
                                // queue drops one rather than stalling output.
                                if !replay {
                                    replies.queue(reply.to_vec());
                                }
                            });
                            &filtered
                        };
                        if !chunk.is_empty() && !output_r.push(chunk) {
                            #[cfg(windows)]
                            if n != 0 {
                                continue;
                            }
                            #[cfg(not(windows))]
                            break;
                        }
                        if n == 0 {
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
                    signal(t);
                }
                // Prompt cannot arrive after finish; nothing to do.
            });
            output_r.finish_reading();
        })
        .map_err(|e| {
            guard.kill();
            spawn_error("reader", e)
        })?;

    let output_e = output;
    let finished_w = finished;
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
            exited.store(true, Ordering::Release);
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
                close_pseudoconsole(&output_e, &CONPTY_LIFECYCLE_LOCK, move || drop(master));
            }
            if let Err(e) = reader_thread.join() {
                log::error!("pty reader thread panicked: {e:?}");
                output_e.fail_reading();
                output_e.finish_reading();
            }
            if let Some(close) = close_agent {
                close();
            }
            // The hub sends the exit frame once the reader drained and every
            // data frame was acknowledged (or the drain deadline passed).
            output_e.set_exit_code(code);
            output_e.wait_finished();
            finished_w.store(true, Ordering::Release);
            reap();
        })
        .map_err(|e| {
            guard.kill();
            spawn_error("waiter", e)
        })?;

    if let Some(commit) = commit_open {
        if let Err(error) = commit(&session) {
            session.close_output();
            drop(guard);
            return Err(error);
        }
    }
    registration.disarm();
    guard.disarm();
    let _ = start_reader.send(());
    Ok(session)
}

/// Unregisters a PTY from the hub unless the spawn completed.
struct Registration {
    hub: Hub,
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
            self.hub.submit(Command::Unregister { id: self.id });
        }
    }
}

#[cfg(test)]
mod output_redaction_tests;
