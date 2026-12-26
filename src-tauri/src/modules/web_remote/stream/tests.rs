use std::sync::Mutex as StdMutex;

use super::*;

#[derive(Clone)]
enum Event {
    Output(Vec<u8>),
    Resize(u16, u16),
}

struct FakeLog {
    events: Vec<Event>,
    /// Sequence before the oldest retained event (truncation point).
    base: u64,
    seq: u64,
}

struct FakeTerminal {
    log: StdMutex<FakeLog>,
    notices: watch::Sender<u64>,
    _keepalive: watch::Receiver<u64>,
    exit: StdMutex<Option<i32>>,
    dimensions: StdMutex<(u16, u16)>,
    writes: StdMutex<Vec<u8>>,
    /// A grid changed outside the log, like a real PTY's.
    live: StdMutex<Option<(u16, u16)>>,
}

impl FakeTerminal {
    fn new(cols: u16, rows: u16, initial: &[u8]) -> Arc<Self> {
        let (notices, keepalive) = watch::channel(0u64);
        let terminal = Arc::new(Self {
            log: StdMutex::new(FakeLog {
                events: Vec::new(),
                base: 0,
                seq: 0,
            }),
            notices,
            _keepalive: keepalive,
            exit: StdMutex::new(None),
            dimensions: StdMutex::new((cols, rows)),
            writes: StdMutex::new(Vec::new()),
            live: StdMutex::new(None),
        });
        if !initial.is_empty() {
            terminal.push(initial);
        }
        terminal
    }

    fn push(&self, bytes: &[u8]) {
        let seq = {
            let mut log = self.log.lock().unwrap();
            log.events.push(Event::Output(bytes.to_vec()));
            log.seq += bytes.len() as u64;
            log.seq
        };
        let _ = self.notices.send(seq);
    }

    fn resize(&self, cols: u16, rows: u16) {
        *self.dimensions.lock().unwrap() = (cols, rows);
        let seq = {
            let mut log = self.log.lock().unwrap();
            log.events.push(Event::Resize(cols, rows));
            log.seq += 1;
            log.seq
        };
        let _ = self.notices.send(seq);
    }

    fn truncate(&self, at: u64) {
        let mut log = self.log.lock().unwrap();
        let mut removed = log.base;
        while removed < at {
            let Some(first) = log.events.first() else {
                break;
            };
            let len = match first {
                Event::Output(bytes) => bytes.len() as u64,
                Event::Resize(..) => 1,
            };
            if removed + len > at {
                break;
            }
            log.events.remove(0);
            removed += len;
        }
        log.base = removed;
    }

    fn exit(&self, code: i32) {
        *self.exit.lock().unwrap() = Some(code);
        let seq = self.log.lock().unwrap().seq;
        let _ = self.notices.send(seq);
    }
}

impl Terminal for FakeTerminal {
    fn subscribe(&self) -> watch::Receiver<u64> {
        self.notices.subscribe()
    }

    fn snapshot(&self) -> ReplaySnapshot {
        let log = self.log.lock().unwrap();
        let (cols, rows) = *self.dimensions.lock().unwrap();
        ReplaySnapshot {
            events: log
                .events
                .iter()
                .map(|event| match event {
                    Event::Output(bytes) => ReplayEvent::Output {
                        bytes: bytes.clone(),
                    },
                    Event::Resize(cols, rows) => ReplayEvent::Resize {
                        cols: *cols,
                        rows: *rows,
                    },
                })
                .collect(),
            sequence: log.seq,
            cols,
            rows,
            truncated: log.base > 0,
            sizes: Vec::new(),
        }
    }

    fn replay_after(&self, checkpoint: u64) -> Result<Vec<ReplayEvent>, ReplayError> {
        let log = self.log.lock().unwrap();
        if checkpoint > log.seq {
            return Err(ReplayError::InvalidCheckpoint);
        }
        if checkpoint < log.base {
            return Err(ReplayError::Truncated);
        }
        let mut at = log.base;
        let mut out = Vec::new();
        for event in &log.events {
            let len = match event {
                Event::Output(bytes) => bytes.len() as u64,
                Event::Resize(..) => 1,
            };
            let end = at + len;
            if end > checkpoint {
                match event {
                    Event::Output(bytes) if at < checkpoint => {
                        out.push(ReplayEvent::Output {
                            bytes: bytes[(checkpoint - at) as usize..].to_vec(),
                        });
                    }
                    Event::Output(bytes) => out.push(ReplayEvent::Output {
                        bytes: bytes.clone(),
                    }),
                    Event::Resize(cols, rows) => out.push(ReplayEvent::Resize {
                        cols: *cols,
                        rows: *rows,
                    }),
                }
            }
            at = end;
        }
        Ok(out)
    }

    fn exit_code(&self) -> Option<i32> {
        *self.exit.lock().unwrap()
    }

    fn theme(&self) -> Option<TerminalColors> {
        None
    }

    fn write_remote<'a>(
        &'a self,
        bytes: Vec<u8>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), String>> + Send + 'a>> {
        self.writes.lock().unwrap().extend_from_slice(&bytes);
        Box::pin(async { Ok(()) })
    }

    fn resize_remote(&self, _cols: u16, _rows: u16) -> Result<(), String> {
        Ok(())
    }

    fn size(&self) -> Option<(u16, u16)> {
        *self.live.lock().unwrap()
    }
}

fn device() -> (Arc<DeviceStore>, String) {
    let store = Arc::new(DeviceStore::memory());
    let (_info, token) = store.add("test");
    let caller = store.authenticate(&token).unwrap();
    (store, caller.id)
}

fn collect(rx: &mut mpsc::Receiver<Item>) -> String {
    let mut text = String::new();
    while let Ok(item) = rx.try_recv() {
        let frame = item.expect("no stream errors");
        if let Ok(data) = frame.into_data() {
            text.push_str(&String::from_utf8_lossy(&data));
        }
    }
    text
}

fn start(
    terminal: Arc<FakeTerminal>,
    resume: Option<u64>,
) -> (tokio::runtime::Runtime, mpsc::Receiver<Item>) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let (tx, rx) = mpsc::channel(sse::STREAM_BUFFER);
    let (devices, device_id) = device();
    let slot = Arc::new(StreamLimits::default())
        .acquire(&device_id)
        .unwrap();
    let terminal: Arc<dyn Terminal> = terminal;
    runtime.spawn(run(terminal.clone(), resume, tx, devices, device_id, slot));
    (runtime, rx)
}

#[test]
fn a_resize_outside_the_log_reaches_the_viewer_once() {
    let terminal = FakeTerminal::new(80, 24, b"hi");
    *terminal.live.lock().unwrap() = Some((80, 24));
    let (runtime, mut rx) = start(terminal.clone(), None);
    let wait = || runtime.block_on(async { tokio::time::sleep(Duration::from_millis(50)).await });
    wait();
    let first = collect(&mut rx);
    assert!(first.contains("event: snapshot"), "{first}");
    assert!(
        !first.contains("event: resize"),
        "size already in meta: {first}"
    );

    *terminal.live.lock().unwrap() = Some((140, 45));
    terminal.push(b"!");
    wait();
    let next = collect(&mut rx);
    assert_eq!(next.matches("event: resize").count(), 1, "{next}");
    assert!(
        next.contains("\"cols\":140") && next.contains("\"rows\":45"),
        "{next}"
    );

    terminal.push(b"?");
    wait();
    assert!(!collect(&mut rx).contains("event: resize"));
}

#[test]
fn a_viewer_gets_meta_then_a_snapshot_then_only_the_new_output() {
    let terminal = FakeTerminal::new(100, 30, b"hello");
    let (runtime, mut rx) = start(terminal.clone(), None);
    runtime.block_on(async {
        tokio::time::sleep(Duration::from_millis(50)).await;
    });
    let first = collect(&mut rx);
    assert!(first.contains("event: meta"), "{first}");
    assert!(first.contains("\"cols\":100"), "{first}");
    assert!(first.contains("event: snapshot"), "{first}");
    assert!(first.contains("aGVsbG8="), "base64 of hello: {first}");

    terminal.push(b"world");
    runtime.block_on(async {
        tokio::time::sleep(Duration::from_millis(50)).await;
    });
    let next = collect(&mut rx);
    assert!(next.contains("event: data"), "{next}");
    assert!(next.contains("d29ybGQ="), "{next}");
    assert!(!next.contains("aGVsbG8="), "no repeated snapshot: {next}");

    terminal.resize(120, 40);
    runtime.block_on(async {
        tokio::time::sleep(Duration::from_millis(50)).await;
    });
    let resized = collect(&mut rx);
    assert!(resized.contains("event: resize"), "{resized}");
    assert!(resized.contains("\"cols\":120"), "{resized}");
}

#[test]
fn a_reconnect_resumes_after_its_last_event_id_without_duplicates() {
    let terminal = FakeTerminal::new(80, 24, b"hello");
    terminal.push(b"world");
    let (runtime, mut rx) = start(terminal, Some(5));
    runtime.block_on(async {
        tokio::time::sleep(Duration::from_millis(50)).await;
    });
    let events = collect(&mut rx);
    assert!(!events.contains("event: snapshot"), "{events}");
    assert!(events.contains("d29ybGQ="), "{events}");
    assert!(!events.contains("aGVsbG8="), "{events}");
    assert!(events.contains("id: 10"), "{events}");
}

fn settle(runtime: &tokio::runtime::Runtime) {
    runtime.block_on(async { tokio::time::sleep(Duration::from_millis(20)).await });
}

/// Reads until the stream is quiet, then returns the events as (name, id, bytes).
fn read_all(
    runtime: &tokio::runtime::Runtime,
    rx: &mut mpsc::Receiver<Item>,
) -> Vec<(String, u64, Vec<u8>)> {
    use base64::Engine as _;
    let mut text = String::new();
    loop {
        let part = collect(rx);
        if part.is_empty() {
            break;
        }
        text.push_str(&part);
        settle(runtime);
    }
    text.split_terminator("\n\n")
        .map(|event| {
            let field = |name: &str| {
                event
                    .lines()
                    .find_map(|line| line.strip_prefix(name))
                    .unwrap_or_default()
            };
            let bytes = match field("event: ") {
                "data" | "snapshot" => base64::engine::general_purpose::STANDARD
                    .decode(field("data: "))
                    .unwrap(),
                _ => Vec::new(),
            };
            (
                field("event: ").to_string(),
                field("id: ").parse().unwrap_or(0),
                bytes,
            )
        })
        .collect()
}

#[test]
fn a_page_that_reads_late_still_gets_every_line() {
    let terminal = FakeTerminal::new(80, 24, b"");
    let (runtime, mut rx) = start(terminal.clone(), None);
    settle(&runtime);
    // One event per line, more than the queue holds, before the page reads.
    let mut printed = Vec::new();
    for n in 1..=300 {
        let line = format!("line {n}\r\n");
        terminal.push(line.as_bytes());
        printed.extend_from_slice(line.as_bytes());
        runtime.block_on(tokio::task::yield_now());
    }
    terminal.exit(0);
    let events = read_all(&runtime, &mut rx);
    let mut got = Vec::new();
    for (name, id, bytes) in &events {
        got.extend_from_slice(bytes);
        if name == "data" {
            assert_eq!(*id, got.len() as u64, "a gap before this event");
        }
    }
    assert_eq!(
        String::from_utf8_lossy(&got),
        String::from_utf8_lossy(&printed)
    );
    assert_eq!(events.last().unwrap().0, "exit", "exit follows the output");
}

#[test]
fn a_page_that_falls_past_the_log_gets_a_snapshot_not_a_gap() {
    let terminal = FakeTerminal::new(80, 24, b"");
    let (runtime, mut rx) = start(terminal.clone(), None);
    settle(&runtime);
    for _ in 0..300 {
        terminal.push(b"0123456789");
        runtime.block_on(tokio::task::yield_now());
    }
    // The log keeps only its last lines while the page reads nothing.
    terminal.truncate(2900);
    let events = read_all(&runtime, &mut rx);
    let (name, id, bytes) = events.last().unwrap();
    assert_eq!((name.as_str(), *id, bytes.len()), ("snapshot", 3000, 100));
}

#[test]
fn a_checkpoint_older_than_the_log_leads_to_a_snapshot() {
    let terminal = FakeTerminal::new(80, 24, b"hello");
    terminal.push(b"world");
    terminal.truncate(5);
    let (runtime, mut rx) = start(terminal, Some(0));
    runtime.block_on(async {
        tokio::time::sleep(Duration::from_millis(50)).await;
    });
    let events = collect(&mut rx);
    assert!(events.contains("event: snapshot"), "{events}");
    assert!(events.contains("\"truncated\":true"), "{events}");
}

#[test]
fn an_exit_ends_the_stream_with_its_code() {
    let terminal = FakeTerminal::new(80, 24, b"bye");
    terminal.exit(3);
    let (runtime, mut rx) = start(terminal, None);
    runtime.block_on(async {
        tokio::time::sleep(Duration::from_millis(150)).await;
    });
    let events = collect(&mut rx);
    assert!(events.contains("event: exit"), "{events}");
    assert!(events.contains("\"code\":3"), "{events}");
}

#[test]
fn typed_bytes_reach_the_terminal_in_order() {
    let terminal = FakeTerminal::new(80, 24, b"");
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    runtime.block_on(async {
        let terminal: Arc<dyn Terminal> = terminal.clone();
        terminal.write_remote(b"one".to_vec()).await.unwrap();
        terminal.write_remote(b"two".to_vec()).await.unwrap();
    });
    assert_eq!(&*terminal.writes.lock().unwrap(), b"onetwo");
}

#[test]
fn each_device_may_hold_sixteen_streams() {
    let limits = Arc::new(StreamLimits::default());
    let slots: Vec<_> = (0..MAX_STREAMS_PER_DEVICE)
        .map(|_| limits.acquire("phone").expect("a slot"))
        .collect();
    assert!(limits.acquire("phone").is_none());
    assert!(
        limits.acquire("laptop").is_some(),
        "other devices unaffected"
    );
    drop(slots);
    assert!(limits.acquire("phone").is_some(), "dropping frees slots");
}

#[test]
fn only_listed_ptys_can_be_streamed() {
    let tabs = TabRegistry::new();
    assert!(!listed(&tabs, 7));
}
