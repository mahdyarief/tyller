use super::*;
use tyller_workspace_core::env::WorkspaceEnv;
use tyller_workspace_core::host::HostWorkspace;

#[test]
fn a_raised_cancel_flag_reaches_the_walk() {
    let dir = tempfile::tempdir().unwrap();
    let ws = HostWorkspace::new(WorkspaceEnv::Local);
    let root = ws.canonicalize(&dir.path().to_string_lossy()).unwrap();
    std::fs::write(format!("{root}/a.txt"), "a").unwrap();
    let roots = Roots::new(&ws, std::slice::from_ref(&root)).unwrap();
    let call = || Call::ListFiles {
        root: root.clone(),
        show_hidden: false,
        max_depth: None,
    };
    let run = |cancelled: bool| handle(&ws, &roots, None, call(), &AtomicBool::new(cancelled));
    assert!(matches!(run(false), Ok(Reply::Files(Some(_)))));
    assert_eq!(run(true), Ok(Reply::Files(None)));
}

#[derive(Clone, Default)]
struct Sink(Arc<Mutex<Vec<u8>>>);

impl Write for Sink {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Runs `read_loop` over `messages` with request 5 already in flight;
/// returns what it wrote, what it queued and request 5's cancel flag.
fn loop_over(messages: &[Envelope]) -> (Vec<Envelope>, Vec<CallId>, bool) {
    let mut input = Vec::new();
    for message in messages {
        write_frame(&mut input, &encode(message).unwrap(), MAX_FRAME).unwrap();
    }
    let sink = Sink::default();
    let output: Output = Arc::new(Mutex::new(Box::new(sink.clone())));
    let ws = HostWorkspace::new(WorkspaceEnv::Local);
    let flag = Arc::new(AtomicBool::new(false));
    let in_flight: InFlight = Arc::new(Mutex::new(HashMap::from([(5, flag.clone())])));
    let (jobs, queued) = mpsc::channel();
    let emit: Emit = Arc::new(|_| {});
    read_loop(
        &mut &input[..],
        &Session {
            output: &output,
            ws: &ws,
            roots: &RwLock::default(),
            watches: &crate::watch::Watches::new(Arc::new(|_| {})),
            in_flight: &in_flight,
            jobs: &jobs,
            ptys: &Ptys::default(),
            home: None,
            emit: &emit,
            client_id: 1,
            host_mode: false,
        },
    )
    .unwrap();
    let written = sink.0.lock().unwrap().clone();
    let mut reader = &written[..];
    let mut out = Vec::new();
    while let Some(body) = read_frame(&mut reader, MAX_FRAME).unwrap() {
        out.push(decode(&body).unwrap());
    }
    (
        out,
        queued.try_iter().map(|job| job.id).collect(),
        flag.load(Ordering::Relaxed),
    )
}

#[test]
fn a_second_request_with_an_id_in_flight_is_refused_not_run() {
    let call = || Call::Metadata { path: "/x".into() };
    let (out, queued, _) = loop_over(&[
        Envelope::Request {
            id: 5,
            call: call(),
        },
        Envelope::Request {
            id: 6,
            call: call(),
        },
    ]);
    assert_eq!(queued, [6]);
    assert!(matches!(
        &out[..],
        [Envelope::Response {
            id: 5,
            result: Err(WireError::Protocol(_))
        }]
    ));
}

#[test]
fn cancel_raises_the_flag_of_the_request_it_names() {
    let (_, _, raised) = loop_over(&[Envelope::Cancel { id: 6 }]);
    assert!(!raised);
    let (out, _, raised) = loop_over(&[Envelope::Cancel { id: 5 }]);
    assert!(raised);
    assert!(out.is_empty(), "a cancel is not answered itself");
}
