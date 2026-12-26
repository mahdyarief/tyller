use super::*;
use std::io::{PipeReader, PipeWriter};
use std::sync::atomic::AtomicBool;
use tyller_workspace_core::confined::Confine;
use tyller_workspace_core::grep::GrepPattern;
use tyller_workspace_core::workspace::EntryKind;

/// The agent's end of the pipes, driven by hand.
struct Fake {
    from_client: PipeReader,
    to_client: Option<PipeWriter>,
}

impl Fake {
    fn recv(&mut self) -> Option<Envelope> {
        read_frame(&mut self.from_client, MAX_FRAME)
            .unwrap()
            .map(|body| decode(&body).unwrap())
    }

    fn send(&mut self, envelope: &Envelope) {
        let body = encode(envelope).unwrap();
        write_frame(self.to_client.as_mut().unwrap(), &body, MAX_FRAME).unwrap();
    }

    fn request(&mut self) -> (CallId, Call) {
        match self.recv() {
            Some(Envelope::Request { id, call }) => (id, call),
            other => panic!("expected a request, got {other:?}"),
        }
    }

    fn reply(&mut self, id: CallId, result: Result<Reply, WireError>) {
        self.send(&Envelope::Response { id, result });
    }
}

fn agent_hello(capabilities: &[&str]) -> Hello {
    Hello::local("tyller-agent", "0.0.0-fake", capabilities)
}

fn options() -> Options {
    Options {
        connect_timeout: Duration::from_secs(5),
        call_timeout: Duration::from_secs(5),
        walk_timeout: Duration::from_secs(5),
        poll: Duration::from_millis(5),
        ..Options::default()
    }
}

/// Connects through pipes; `script` plays the agent's side of the
/// handshake and `SetRoots`.
fn connect_with(options: Options, capabilities: &[&str]) -> (io::Result<RemoteWorkspace>, Fake) {
    let (from_client, client_out) = io::pipe().unwrap();
    let (client_in, to_client) = io::pipe().unwrap();
    let mut fake = Fake {
        from_client,
        to_client: Some(to_client),
    };
    let capabilities: Vec<String> = capabilities.iter().map(|c| c.to_string()).collect();
    let handle = thread::spawn(move || {
        let caps: Vec<&str> = capabilities.iter().map(String::as_str).collect();
        let Some(Envelope::Hello(_)) = fake.recv() else {
            panic!("the client says Hello")
        };
        fake.send(&Envelope::Hello(agent_hello(&caps)));
        if caps.contains(&CAP_WORKSPACE) {
            // A refused handshake sends no SetRoots at all.
            match fake.recv() {
                Some(Envelope::Request { id, call }) => {
                    assert_eq!(
                        call,
                        Call::SetRoots {
                            roots: vec!["/srv/repo".into()]
                        }
                    );
                    fake.reply(id, Ok(Reply::Unit));
                }
                None => {}
                other => panic!("expected SetRoots, got {other:?}"),
            }
        }
        fake
    });
    let ws = RemoteWorkspace::connect(
        client_in,
        client_out,
        WorkspaceEnv::Local,
        vec!["/srv/repo".into()],
        options,
    );
    (ws, handle.join().unwrap())
}

fn connect() -> (RemoteWorkspace, Fake) {
    let (ws, fake) = connect_with(options(), &[CAP_WORKSPACE]);
    (ws.unwrap(), fake)
}

fn meta(len: u64) -> Meta {
    Meta {
        kind: EntryKind::File,
        len,
        mtime_ms: 0,
        readonly: false,
        token: len.to_string(),
    }
}

#[test]
fn connecting_shakes_hands_and_sets_the_roots() {
    let (ws, _fake) = connect();
    assert_eq!(ws.session().peer.program, "tyller-agent");
    assert!(ws.session().has(CAP_WORKSPACE));
}

#[test]
fn host_operations_without_the_host_capability_are_refused_before_the_wire() {
    use crate::handshake::CAP_HOST;
    // CAP_WORKSPACE only: no host.v1 was negotiated.
    let (ws, mut fake) = connect();
    // pty_close is NOT refused here: stdio agents serve it (see
    // pty_close docs), so only the host-mode operations are gated.
    for error in [
        ws.host_list().unwrap_err(),
        ws.pty_attach(3, 0).unwrap_err(),
        ws.pty_detach(3).unwrap_err(),
    ] {
        assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
        assert!(error.to_string().contains(CAP_HOST), "{error}");
    }
    assert!(ws.pty_attach_events(3).is_err());
    // Nothing reached the agent: the next frame is a fresh metadata call.
    let ws = Arc::new(ws);
    let next = {
        let ws = ws.clone();
        thread::spawn(move || ws.metadata("/srv/repo/a").map(|m| m.len))
    };
    let (id, call) = fake.request();
    assert_eq!(
        call,
        Call::Metadata {
            path: "/srv/repo/a".into()
        },
        "a refused host operation sent nothing"
    );
    fake.reply(id, Ok(Reply::Meta(meta(1))));
    assert_eq!(next.join().unwrap().unwrap(), 1);
    let _ = &mut fake;
}

#[test]
fn a_v6_peer_is_refused_at_connect() {
    let (from_client, client_out) = io::pipe().unwrap();
    let (client_in, to_client) = io::pipe().unwrap();
    let peer = thread::spawn(move || {
        let mut fake = Fake {
            from_client,
            to_client: Some(to_client),
        };
        let Some(Envelope::Hello(_)) = fake.recv() else {
            panic!("the client says Hello")
        };
        let mut hello = agent_hello(&[CAP_WORKSPACE]);
        hello.protocol = crate::handshake::PROTOCOL_VERSION + 1;
        fake.send(&Envelope::Hello(hello));
    });
    let error = RemoteWorkspace::connect(
        client_in,
        client_out,
        WorkspaceEnv::Local,
        vec!["/srv/repo".into()],
        options(),
    )
    .err()
    .unwrap();
    peer.join().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{error}");
    assert!(error.to_string().contains("speaks 5"), "{error}");
}

#[test]
fn an_agent_without_the_workspace_is_refused() {
    let (ws, _fake) = connect_with(options(), &[]);
    let error = ws.err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains(CAP_WORKSPACE), "{error}");
}

#[test]
fn a_host_of_another_version_serves_when_it_offers_what_is_required() {
    use crate::handshake::CAP_HOST;
    let mut opts = options();
    opts.required = vec![CAP_HOST.into()];
    // The fake says 0.0.0-fake; the app's version is never compared.
    let (ws, _fake) = connect_with(opts, &[CAP_WORKSPACE, CAP_HOST]);
    let ws = ws.expect("a different version with host.v1 is accepted");
    assert!(ws.session().has(CAP_HOST));
}

#[test]
fn a_host_without_the_required_capability_is_refused() {
    use crate::handshake::CAP_HOST;
    let mut opts = options();
    opts.required = vec![CAP_HOST.into()];
    let (ws, _fake) = connect_with(opts, &[CAP_WORKSPACE]);
    let error = ws.err().unwrap();
    assert_eq!(error.kind(), io::ErrorKind::Unsupported);
    assert!(error.to_string().contains(CAP_HOST), "{error}");
}

#[test]
fn an_agent_that_never_says_hello_times_out() {
    let (from_client, client_out) = io::pipe().unwrap();
    let (client_in, _to_client) = io::pipe().unwrap();
    let mut opts = options();
    opts.connect_timeout = Duration::from_millis(100);
    let error = RemoteWorkspace::connect(client_in, client_out, WorkspaceEnv::Local, vec![], opts)
        .err()
        .unwrap();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    drop(from_client);
}

#[test]
fn replies_reach_their_own_caller_when_they_arrive_out_of_order() {
    let (ws, mut fake) = connect();
    let ws = Arc::new(ws);
    let callers: Vec<_> = ["/srv/repo/a", "/srv/repo/bb"]
        .into_iter()
        .map(|path| {
            let ws = ws.clone();
            thread::spawn(move || ws.metadata(path).unwrap().len)
        })
        .collect();
    let first = fake.request();
    let second = fake.request();
    // Answer the later request first; each length is its path's length.
    for (id, call) in [second, first] {
        let Call::Metadata { path } = call else {
            panic!("metadata")
        };
        fake.reply(id, Ok(Reply::Meta(meta(path.len() as u64))));
    }
    let lens: Vec<u64> = callers.into_iter().map(|c| c.join().unwrap()).collect();
    assert_eq!(
        lens,
        ["/srv/repo/a".len() as u64, "/srv/repo/bb".len() as u64]
    );
}

#[test]
fn a_dropped_connection_fails_the_waiting_call_and_every_later_one() {
    let (ws, mut fake) = connect();
    let ws = Arc::new(ws);
    let waiting = {
        let ws = ws.clone();
        thread::spawn(move || ws.metadata("/srv/repo/a"))
    };
    fake.request();
    drop(fake.to_client.take());
    let error = waiting.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
    let later = ws.read_dir("/srv/repo").unwrap_err();
    assert_eq!(later.kind(), io::ErrorKind::ConnectionAborted);
    assert!(later.to_string().contains("closed"), "{later}");
    assert_eq!(
        ws.ping(Duration::from_secs(1)).unwrap_err().kind(),
        io::ErrorKind::ConnectionAborted
    );
}

#[test]
fn an_oversize_write_fails_before_anything_is_sent() {
    let (ws, mut fake) = connect();
    let error = ws
        .write_atomic("/srv/repo/big", &vec![0; MAX_FRAME + 1])
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    let ws = Arc::new(ws);
    let next = {
        let ws = ws.clone();
        thread::spawn(move || ws.metadata("/srv/repo/a"))
    };
    let (id, call) = fake.request();
    assert_eq!(
        call,
        Call::Metadata {
            path: "/srv/repo/a".into()
        },
        "nothing came before it"
    );
    fake.reply(id, Ok(Reply::Meta(meta(1))));
    next.join().unwrap().unwrap();
}

#[test]
fn a_call_past_its_deadline_times_out_and_is_cancelled() {
    let mut opts = options();
    opts.call_timeout = Duration::from_millis(100);
    let (ws, mut fake) = connect_with(opts, &[CAP_WORKSPACE]);
    let ws = ws.unwrap();
    let error = ws.metadata("/srv/repo/slow").unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    let (id, _) = fake.request();
    assert_eq!(fake.recv(), Some(Envelope::Cancel { id }));
    // A late reply is dropped, and the connection still works.
    fake.reply(id, Ok(Reply::Meta(meta(0))));
    let ws = Arc::new(ws);
    let next = {
        let ws = ws.clone();
        thread::spawn(move || ws.metadata("/srv/repo/a").map(|m| m.len))
    };
    let (id, _) = fake.request();
    fake.reply(id, Ok(Reply::Meta(meta(7))));
    assert_eq!(next.join().unwrap().unwrap(), 7);
}

#[test]
fn a_cancelled_grep_tells_the_agent_and_takes_its_answer() {
    let (ws, mut fake) = connect();
    let ws = Arc::new(ws);
    let stop = Arc::new(AtomicBool::new(false));
    let search = {
        let (ws, stop) = (ws.clone(), stop.clone());
        thread::spawn(move || {
            let request = GrepRequest {
                root: "/srv/repo".into(),
                pattern: GrepPattern::Literal { text: "x".into() },
                globs: Vec::new(),
                max_results: None,
            };
            ws.grep(&request, &|| stop.load(Ordering::Relaxed))
        })
    };
    let (id, _) = fake.request();
    stop.store(true, Ordering::Relaxed);
    assert_eq!(fake.recv(), Some(Envelope::Cancel { id }));
    let answer = GrepResponse {
        hits: Vec::new(),
        truncated: false,
        files_scanned: 3,
        cancelled: true,
    };
    fake.reply(id, Ok(Reply::Grep(answer.clone())));
    assert_eq!(search.join().unwrap(), Ok(answer));
}

#[test]
fn a_walk_cancelled_before_it_starts_is_not_sent() {
    let (ws, mut fake) = connect();
    let request = GrepRequest {
        root: "/srv/repo".into(),
        pattern: GrepPattern::Literal { text: "x".into() },
        globs: Vec::new(),
        max_results: None,
    };
    let stopped = ws.grep(&request, &|| true).unwrap();
    assert!(stopped.cancelled && stopped.hits.is_empty());
    assert!(ws.list_files("/srv/repo", false, None, &|| true).is_none());
    let ws = Arc::new(ws);
    let next = {
        let ws = ws.clone();
        thread::spawn(move || ws.metadata("/srv/repo/a"))
    };
    let (id, call) = fake.request();
    assert_eq!(
        call,
        Call::Metadata {
            path: "/srv/repo/a".into()
        },
        "nothing came before it"
    );
    fake.reply(id, Ok(Reply::Meta(meta(1))));
    next.join().unwrap().unwrap();
}

#[test]
fn the_agents_errors_come_back_as_the_same_errors() {
    let (ws, mut fake) = connect();
    let ws = Arc::new(ws);
    let run = |fake: &mut Fake, result: Result<Reply, WireError>| {
        let (id, _) = fake.request();
        fake.reply(id, result);
    };

    let call = {
        let ws = ws.clone();
        thread::spawn(move || ws.metadata("/srv/repo/x"))
    };
    let gone = io::Error::new(io::ErrorKind::NotFound, "No such file or directory");
    run(&mut fake, Err(WireError::from_io(&gone)));
    let error = call.join().unwrap().unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(error.to_string(), gone.to_string());

    let call = {
        let ws = ws.clone();
        thread::spawn(move || {
            let request = ConfinedRead {
                roots: vec![Confine {
                    path: "/srv/repo".into(),
                    subtree: true,
                }],
                secret_policy: true,
                offset: 0,
                limit: 16,
            };
            ws.read_confined("/srv/repo/.env", &request)
        })
    };
    run(
        &mut fake,
        Err(WireError::from(&ConfinedError::Refused(
            "refused a file that may hold secrets".into(),
        ))),
    );
    assert!(matches!(
        call.join().unwrap(),
        Err(ConfinedError::Refused(why)) if why == "refused a file that may hold secrets"
    ));

    let call = {
        let ws = ws.clone();
        thread::spawn(move || {
            ws.glob(&GlobRequest {
                root: "/srv/repo".into(),
                pattern: "[".into(),
                max_results: None,
            })
        })
    };
    run(&mut fake, Err(WireError::Message("invalid glob".into())));
    assert_eq!(call.join().unwrap(), Err("invalid glob".to_string()));

    let call = {
        let ws = ws.clone();
        thread::spawn(move || ws.metadata("/etc/passwd"))
    };
    run(
        &mut fake,
        Err(WireError::Protocol(
            "`/etc/passwd` is outside this session's roots".into(),
        )),
    );
    assert_eq!(
        call.join().unwrap().unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
}

#[test]
fn ping_measures_a_round_trip() {
    let (ws, mut fake) = connect();
    let ws = Arc::new(ws);
    let ping = {
        let ws = ws.clone();
        thread::spawn(move || ws.ping(Duration::from_secs(5)))
    };
    let Some(Envelope::Ping { nonce }) = fake.recv() else {
        panic!("a ping")
    };
    fake.send(&Envelope::Pong { nonce });
    ping.join().unwrap().unwrap();
    assert_eq!(
        ws.ping(Duration::from_millis(50)).unwrap_err().kind(),
        io::ErrorKind::TimedOut
    );
}

fn spec() -> PtySpec {
    PtySpec {
        cwd: None,
        cols: 80,
        rows: 24,
        command: None,
        env: Vec::new(),
        blocks: false,
    }
}

fn data(id: PtyId, bytes: &[u8]) -> Envelope {
    Envelope::PtyData {
        id,
        seq: 1,
        bytes: bytes.to_vec(),
    }
}

#[test]
fn output_and_exit_before_the_open_reply_reach_their_own_terminal() {
    let caps = [CAP_WORKSPACE, CAP_PTY, CAP_HOST];
    let (ws, mut fake) = connect_with(options(), &caps);
    let ws = Arc::new(ws.unwrap());
    let mut open = || {
        let ws = ws.clone();
        let caller = thread::spawn(move || ws.pty_open(spec()).unwrap());
        let (call, Call::PtyOpen { id, .. }) = fake.request() else {
            panic!("an open")
        };
        (caller, call, id)
    };
    let (first, first_call, _) = open();
    let (second, second_call, second_id) = open();
    // The host's own ids may equal an id this client chose for another open.
    let opened = |id| {
        Ok(Reply::PtyOpened {
            program: "sh".into(),
            id: Some(id),
        })
    };
    let exit = |id| Envelope::PtyExit {
        id,
        code: Some(3),
        reason: None,
    };
    fake.send(&data(second_id, b"one "));
    fake.send(&data(second_id, b"two"));
    fake.send(&exit(second_id));
    fake.reply(first_call, opened(second_id));
    fake.send(&data(900, b"early"));
    fake.reply(second_call, opened(900));

    let collect = |events: mpsc::Receiver<PtyEvent>| {
        let mut out = Vec::new();
        loop {
            match events
                .recv_timeout(Duration::from_secs(2))
                .expect("an event")
            {
                PtyEvent::Data(bytes) => out.extend(bytes),
                PtyEvent::Exit { code, .. } => return (out, code),
            }
        }
    };
    let (id, _, events) = first.join().unwrap();
    assert_eq!(id, second_id);
    assert_eq!(collect(events), (b"one two".to_vec(), Some(3)));
    let (id, _, events) = second.join().unwrap();
    assert_eq!(id, 900);
    fake.send(&data(900, b" late"));
    fake.send(&exit(900));
    assert_eq!(collect(events), (b"early late".to_vec(), Some(3)));
}

#[test]
fn frames_of_unknown_terminals_are_bounded_and_dropped_with_the_last_open() {
    let mut opts = options();
    opts.call_timeout = Duration::from_millis(300);
    let (ws, mut fake) = connect_with(opts, &[CAP_WORKSPACE, CAP_PTY, CAP_HOST]);
    let ws = Arc::new(ws.unwrap());
    // A pong comes after every frame sent before it was handled.
    let settle = |fake: &mut Fake| {
        let ping = {
            let ws = ws.clone();
            thread::spawn(move || ws.ping(Duration::from_secs(5)).unwrap())
        };
        loop {
            match fake.recv() {
                Some(Envelope::Ping { nonce }) => break fake.send(&Envelope::Pong { nonce }),
                Some(Envelope::Cancel { .. }) => {}
                other => panic!("a ping, got {other:?}"),
            }
        }
        ping.join().unwrap();
    };
    let held = || ws.shared.ptys.lock().unwrap().early.len();

    fake.send(&data(1000, b"nobody is opening"));
    settle(&mut fake);
    assert_eq!(held(), 0);

    // One open fails, the next one is never answered.
    for answered in [true, false] {
        let caller = {
            let ws = ws.clone();
            thread::spawn(move || ws.pty_open(spec()).map(|_| ()).unwrap_err().kind())
        };
        let (call, _) = fake.request();
        for id in 1000..1100 {
            fake.send(&data(id, b"x"));
        }
        if answered {
            let gone = io::Error::from(io::ErrorKind::NotFound);
            fake.reply(call, Err(WireError::from_io(&gone)));
        }
        let kind = if answered {
            io::ErrorKind::NotFound
        } else {
            io::ErrorKind::TimedOut
        };
        assert_eq!(caller.join().unwrap(), kind);
        settle(&mut fake);
        assert_eq!((held(), ws.shared.ptys.lock().unwrap().opening), (0, 0));
    }

    let mut ptys = Ptys {
        opening: 1,
        ..Ptys::default()
    };
    for id in 0..100 {
        ptys.data(id, vec![0; PTY_CHUNK]);
    }
    for _ in 0..100 {
        ptys.data(0, vec![0; PTY_CHUNK]);
    }
    assert_eq!(ptys.early.len(), 1 + MAX_STRAY_PTYS);
    assert_eq!(ptys.early[&0].bytes.len(), PTY_WINDOW as usize);
}

#[test]
fn dropping_the_workspace_closes_the_agents_input() {
    let (ws, mut fake) = connect();
    drop(ws);
    assert_eq!(fake.recv(), None);
}
