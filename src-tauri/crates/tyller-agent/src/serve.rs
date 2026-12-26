//! The agent's loop: one byte stream in, one out (an SSH session's stdio).
//!
//! The agent says `Hello` first, reads the client's and checks the protocol.
//! Then each `Request` runs on a worker, so a slow search does not hold up a
//! `stat`; responses go out as they finish, matched by id. `SetRoots` runs in
//! order on the reading thread, so every request after it sees the new roots.
//! `Cancel` raises the flag a search polls; the request is still answered.
//! Terminals (`pty.rs`) open in order too, so the keystrokes sent after a
//! `PtyOpen` find their terminal; they run on threads of their own.
//! When the input ends, in-flight work is cancelled and waited for, the
//! terminals are killed, and `serve` returns.

mod calls;

use std::collections::hash_map::Entry;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, RwLock};
use std::thread;

use tyller_remote_protocol::frame::{read_frame, write_frame, FrameError, MAX_FRAME};
use tyller_remote_protocol::handshake::{
    negotiate, Hello, CAP_HOST, CAP_HOST_DETACHED, CAP_HOST_EXIT_MEMORY, CAP_HOST_REPLAY, CAP_PTY,
    CAP_WORKSPACE,
};
use tyller_remote_protocol::message::{decode, encode, Call, CallId, Envelope, Reply, WireError};
use tyller_workspace_core::workspace::Workspace;

use crate::pty::{ClientId, Emit, Ptys};
use crate::roots::Roots;
use crate::watch::Watches;

use calls::{handle, pty_cwd};

pub const PROGRAM: &str = "tyller-agent";

pub struct Options {
    pub version: String,
    /// Requests that may run at once.
    pub workers: usize,
    /// The user's home directory, for `Home` (`$HOME` by default).
    pub home: Option<String>,
    /// Host mode: terminals outlive this connection and the host mints ids.
    pub host_mode: bool,
}

impl Default for Options {
    fn default() -> Self {
        let cores = thread::available_parallelism().map_or(4, |n| n.get());
        Self {
            version: env!("CARGO_PKG_VERSION").to_string(),
            workers: cores.clamp(2, 8),
            home: std::env::var("HOME").ok().filter(|h| !h.is_empty()),
            host_mode: false,
        }
    }
}

type Output = Arc<Mutex<Box<dyn Write + Send>>>;
type InFlight = Arc<Mutex<HashMap<CallId, Arc<AtomicBool>>>>;

struct Job {
    id: CallId,
    call: Call,
    cancel: Arc<AtomicBool>,
}

/// Serves `ws` until `input` ends. `Ok` on a clean end of input; an error
/// for a protocol mismatch, a malformed frame or a message it cannot decode.
pub fn serve(
    input: impl Read,
    output: impl Write + Send + 'static,
    ws: Arc<dyn Workspace>,
    options: Options,
) -> io::Result<()> {
    let ptys = if options.host_mode {
        Ptys::host()
    } else {
        Ptys::connection_scoped()
    };
    serve_with_ptys(input, output, ws, options, ptys)
}

/// `serve` over a terminal set the caller owns (the host process, R2, shares
/// one set across connections; tests share one across two connections).
pub fn serve_with_ptys(
    mut input: impl Read,
    output: impl Write + Send + 'static,
    ws: Arc<dyn Workspace>,
    options: Options,
    ptys: Ptys,
) -> io::Result<()> {
    let output: Output = Arc::new(Mutex::new(Box::new(output)));
    let caps: &[&str] = if options.host_mode {
        &[
            CAP_WORKSPACE,
            CAP_PTY,
            CAP_HOST,
            CAP_HOST_REPLAY,
            CAP_HOST_EXIT_MEMORY,
            CAP_HOST_DETACHED,
        ]
    } else {
        &[
            CAP_WORKSPACE,
            CAP_PTY,
            tyller_remote_protocol::handshake::CAP_SHELLS,
        ]
    };
    let ours = Hello::local(PROGRAM, &options.version, caps);
    send(&output, &Envelope::Hello(ours.clone()))?;
    match read_envelope(&mut input)? {
        Some(Envelope::Hello(theirs)) => {
            negotiate(&ours, &theirs, &[]).map_err(|e| invalid(e.to_string()))?;
        }
        Some(other) => return Err(invalid(format!("expected Hello, got {other:?}"))),
        None => return Ok(()),
    }

    let watches = {
        let output = output.clone();
        Watches::new(Arc::new(move |paths| {
            // The client may be gone; the read loop notices when input ends.
            let _ = send(&output, &Envelope::Changed { paths });
        }))
    };
    let home = Arc::new(options.home);
    let roots = Arc::new(RwLock::new(Roots::default()));
    let in_flight: InFlight = Arc::default();
    let (jobs, queue) = mpsc::channel::<Job>();
    let queue = Arc::new(Mutex::new(queue));
    let workers: Vec<_> = (0..options.workers.max(1))
        .map(|_| {
            let (queue, output, ws, roots, in_flight, home) = (
                queue.clone(),
                output.clone(),
                ws.clone(),
                roots.clone(),
                in_flight.clone(),
                home.clone(),
            );
            thread::spawn(move || loop {
                let job = match queue.lock().unwrap().recv() {
                    Ok(job) => job,
                    Err(_) => return,
                };
                let roots = roots.read().unwrap().clone();
                let result = handle(ws.as_ref(), &roots, home.as_deref(), job.call, &job.cancel);
                in_flight.lock().unwrap().remove(&job.id);
                // The client may be gone; the loop notices when input ends.
                let _ = respond(&output, job.id, result);
            })
        })
        .collect();

    let emit: Emit = {
        let output = output.clone();
        Arc::new(move |envelope| {
            // The client may be gone; the read loop notices when input ends.
            let _ = send(&output, &envelope);
        })
    };
    static NEXT_CLIENT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let client_id: ClientId = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
    let outcome = read_loop(
        &mut input,
        &Session {
            output: &output,
            ws: ws.as_ref(),
            roots: &roots,
            watches: &watches,
            in_flight: &in_flight,
            jobs: &jobs,
            ptys: &ptys,
            home: home.as_deref(),
            emit: &emit,
            client_id,
            host_mode: options.host_mode,
        },
    );
    drop(watches);
    if options.host_mode {
        ptys.detach_all(client_id);
    } else {
        ptys.close_all("the session ended");
    }

    for cancel in in_flight.lock().unwrap().values() {
        cancel.store(true, Ordering::Relaxed);
    }
    drop(jobs);
    for worker in workers {
        let _ = worker.join();
    }
    outcome
}

/// What the reading thread works with.
struct Session<'a> {
    output: &'a Output,
    ws: &'a dyn Workspace,
    roots: &'a RwLock<Roots>,
    watches: &'a Watches,
    in_flight: &'a InFlight,
    jobs: &'a mpsc::Sender<Job>,
    ptys: &'a Ptys,
    home: Option<&'a str>,
    emit: &'a Emit,
    client_id: ClientId,
    host_mode: bool,
}

fn read_loop(input: &mut impl Read, session: &Session) -> io::Result<()> {
    let Session {
        output,
        ws,
        roots,
        watches,
        in_flight,
        jobs,
        ptys,
        home,
        emit,
        client_id,
        host_mode,
    } = *session;
    while let Some(envelope) = read_envelope(input)? {
        match envelope {
            Envelope::Request {
                id,
                call: Call::SetRoots { roots: wanted },
            } => {
                let result = Roots::new(ws, &wanted)
                    .map(|new| {
                        *roots.write().unwrap() = new;
                        Reply::Unit
                    })
                    .map_err(|e| WireError::from_io(&e));
                respond(output, id, result)?;
            }
            // In order with `SetRoots`, and against the roots it set.
            Envelope::Request {
                id,
                call: Call::SetWatch { dirs, files },
            } => {
                let roots = roots.read().unwrap().clone();
                let result = watches
                    .set(ws, &roots, &dirs, &files)
                    .map(|()| Reply::Unit)
                    .map_err(|e| WireError::from_io(&e));
                respond(output, id, result)?;
            }
            // In order, so later keystrokes find the terminal.
            Envelope::Request {
                id,
                call: Call::PtyOpen { id: pty, spec },
            } => {
                let roots = roots.read().unwrap().clone();
                let (want, given) = if host_mode {
                    let minted = ptys.mint();
                    (minted, Some(minted))
                } else {
                    (pty, None)
                };
                let result = pty_cwd(ws, &roots, spec.cwd.as_deref()).and_then(|cwd| {
                    ptys.open(want, &spec, &cwd, home, client_id, emit.clone())
                        .map(|program| Reply::PtyOpened { program, id: given })
                        .map_err(|e| WireError::from_io(&e))
                });
                respond(output, id, result)?;
            }
            Envelope::Request {
                id,
                call: Call::HostList,
            } => {
                if !host_mode {
                    respond(
                        output,
                        id,
                        Err(WireError::Protocol(
                            "this peer has no host mode (host.v1)".into(),
                        )),
                    )?;
                } else {
                    respond(output, id, Ok(Reply::HostPtys(ptys.list())))?;
                }
            }
            Envelope::Request {
                id,
                call: Call::PtyAttach { id: pty, after_seq },
            } => {
                if !host_mode {
                    respond(
                        output,
                        id,
                        Err(WireError::Protocol(
                            "this peer has no host mode (host.v1)".into(),
                        )),
                    )?;
                } else {
                    let result = ptys
                        .attach_at(pty, client_id, emit.clone(), after_seq)
                        .map(Reply::PtySnapshot)
                        .ok_or_else(|| WireError::Protocol(format!("terminal {pty} is not open")));
                    respond(output, id, result)?;
                }
            }
            Envelope::Request {
                id,
                call:
                    Call::PtyAttachDetached {
                        id: pty,
                        started_ms,
                        instance,
                        after_seq,
                    },
            } => {
                let result = if host_mode {
                    ptys.attach_detached(
                        pty,
                        started_ms,
                        &instance,
                        client_id,
                        emit.clone(),
                        after_seq,
                    )
                    .map(Reply::PtySnapshot)
                    .map_err(|error| WireError::from_io(&error))
                } else {
                    Err(WireError::Protocol(
                        "this peer has no host mode (host.v1)".into(),
                    ))
                };
                respond(output, id, result)?;
            }
            Envelope::Request {
                id,
                call:
                    Call::PtyClaimSize {
                        id: pty,
                        cols,
                        rows,
                    },
            } => {
                if !host_mode {
                    respond(
                        output,
                        id,
                        Err(WireError::Protocol(
                            "this peer has no host mode (host.v1)".into(),
                        )),
                    )?;
                } else {
                    let result = ptys
                        .claim_size(pty, client_id, cols, rows)
                        .map(Reply::PtySize)
                        .ok_or_else(|| WireError::Protocol(format!("terminal {pty} is not open")));
                    respond(output, id, result)?;
                }
            }
            Envelope::Request {
                id,
                call:
                    Call::PtyCloseDetached {
                        id: pty,
                        started_ms,
                        instance,
                    },
            } => {
                let result = if host_mode {
                    ptys.close_detached(pty, started_ms, &instance, ptys.instance_id())
                        .map(|()| Reply::Unit)
                        .map_err(|error| WireError::from_io(&error))
                } else {
                    Err(WireError::Protocol(
                        "this peer has no host mode (host.v1)".into(),
                    ))
                };
                respond(output, id, result)?;
            }
            Envelope::Request { id, call } => {
                let cancel = Arc::new(AtomicBool::new(false));
                let duplicate = match in_flight.lock().unwrap().entry(id) {
                    Entry::Occupied(_) => true,
                    Entry::Vacant(slot) => {
                        slot.insert(cancel.clone());
                        false
                    }
                };
                if duplicate {
                    let why = format!("request {id} is already in flight");
                    respond(output, id, Err(WireError::Protocol(why)))?;
                } else {
                    let _ = jobs.send(Job { id, call, cancel });
                }
            }
            Envelope::Cancel { id } => {
                if let Some(cancel) = in_flight.lock().unwrap().get(&id) {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
            Envelope::Ping { nonce } => send(output, &Envelope::Pong { nonce })?,
            Envelope::Pong { .. } => {}
            Envelope::PtyWrite { id, bytes } => ptys.write(id, client_id, bytes),
            Envelope::PtyResize { id, cols, rows } => {
                let _ = ptys.resize(id, client_id, cols, rows);
            }
            Envelope::PtyDetach { id } => ptys.detach(id, client_id),
            Envelope::PtyClose { id } => ptys.close(id),
            Envelope::PtyCredit { id, bytes } => ptys.credit(id, bytes),
            other @ (Envelope::Hello(_)
            | Envelope::Response { .. }
            | Envelope::Changed { .. }
            | Envelope::PtyData { .. }
            | Envelope::PtyExit { .. }
            | Envelope::PtyFacts { .. }) => {
                return Err(invalid(format!(
                    "unexpected message from the client: {other:?}"
                )));
            }
        }
    }
    Ok(())
}

fn respond(output: &Output, id: CallId, result: Result<Reply, WireError>) -> io::Result<()> {
    let body = encode(&Envelope::Response { id, result }).map_err(|e| invalid(e.to_string()))?;
    if body.len() > MAX_FRAME {
        let why = format!(
            "the reply is {} bytes, over the {MAX_FRAME}-byte frame limit",
            body.len()
        );
        return send(
            output,
            &Envelope::Response {
                id,
                result: Err(WireError::Protocol(why)),
            },
        );
    }
    write_body(output, &body)
}

fn send(output: &Output, envelope: &Envelope) -> io::Result<()> {
    let body = encode(envelope).map_err(|e| invalid(e.to_string()))?;
    write_body(output, &body)
}

fn write_body(output: &Output, body: &[u8]) -> io::Result<()> {
    let mut output = output.lock().unwrap();
    write_frame(&mut *output, body, MAX_FRAME).map_err(frame_error)
}

fn read_envelope(input: &mut impl Read) -> io::Result<Option<Envelope>> {
    match read_frame(input, MAX_FRAME).map_err(frame_error)? {
        Some(body) => decode(&body).map(Some).map_err(|e| invalid(e.to_string())),
        None => Ok(None),
    }
}

fn frame_error(error: FrameError) -> io::Error {
    match error {
        FrameError::Io(error) => error,
        other => invalid(other.to_string()),
    }
}

fn invalid(message: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests;
