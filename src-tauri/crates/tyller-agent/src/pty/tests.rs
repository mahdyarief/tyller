use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

/// Output without end, as fast as it is read.
struct Flood;

impl Read for Flood {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        buffer.fill(b'x');
        Ok(buffer.len())
    }
}

fn settle(sent: &AtomicU64) -> u64 {
    let mut last = u64::MAX;
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        thread::sleep(Duration::from_millis(50));
        let now = sent.load(Ordering::SeqCst);
        if now == last {
            return now;
        }
        last = now;
    }
    panic!("the reader never stopped");
}

#[test]
fn an_ended_terminal_waits_for_a_slow_client_but_not_for_a_quiet_one() {
    let (_done, reader_done) = mpsc::channel::<()>();
    // Quiet, with room: given up on after DRAIN.
    let started = Instant::now();
    wait_for_the_last_output(&reader_done, &Window::default());
    assert!(started.elapsed() < DRAIN * 2);

    // Waiting only for credit: still waited on, until the window ends.
    let window = Arc::new(Window::default());
    window.state.lock().unwrap().0 = PTY_WINDOW;
    let waiting = {
        let window = window.clone();
        thread::spawn(move || wait_for_the_last_output(&reader_done, &window))
    };
    thread::sleep(DRAIN + Duration::from_millis(700));
    assert!(
        !waiting.is_finished(),
        "gave up on output the client will read"
    );
    window.end();
    waiting.join().unwrap();
}

/// Output in reads of an odd size, as a Unix terminal gives it (never a
/// multiple of the chunk).
struct OddFlood;

impl Read for OddFlood {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let n = buffer.len().min(4095);
        buffer[..n].fill(b'y');
        Ok(n)
    }
}

/// A bare `Pty` for pumping, with one client recording what it gets.
fn fake_pty(id: PtyId, emit: Emit) -> Arc<Pty> {
    Arc::new(Pty {
        id,
        input: mpsc::channel().0,
        master: Mutex::new(None),
        killer: Mutex::new(Box::new(NoKill)),
        window: Window::default(),
        ended: Mutex::new(false),
        reason: Mutex::new(None),
        replay: Mutex::new(ReplayLog::new(80, 24)),
        info: Mutex::new(PtyState {
            cols: 80,
            rows: 24,
            cwd: None,
            title: None,
            agent: None,
            exit: None,
            controller: None,
            started_ms: 0,
        }),
        clients: Mutex::new(BTreeMap::from([(1, emit)])),
    })
}

#[derive(Debug)]
struct NoKill;

impl ChildKiller for NoKill {
    fn kill(&mut self) -> io::Result<()> {
        Ok(())
    }

    fn clone_killer(&self) -> Box<dyn ChildKiller + Send + Sync> {
        Box::new(NoKill)
    }
}

#[test]
fn reads_of_any_size_never_go_past_the_window() {
    let sent = Arc::new(AtomicU64::new(0));
    let emit: Emit = {
        let sent = sent.clone();
        Arc::new(move |envelope| {
            let Envelope::PtyData { bytes, .. } = envelope else {
                panic!("only data");
            };
            sent.fetch_add(bytes.len() as u64, Ordering::SeqCst);
        })
    };
    let pty = fake_pty(7, emit);
    let pumping = {
        let pty = pty.clone();
        thread::spawn(move || pump(OddFlood, &pty))
    };
    assert_eq!(
        settle(&sent),
        PTY_WINDOW,
        "exactly the window, never past it"
    );
    pty.window.credit(10_000);
    assert_eq!(settle(&sent), PTY_WINDOW + 10_000);
    pty.window.end();
    pumping.join().unwrap();
}

#[test]
fn a_flood_stops_at_the_window_and_moves_on_with_credit() {
    let sent = Arc::new(AtomicU64::new(0));
    let frames = Arc::new(AtomicU64::new(0));
    let emit: Emit = {
        let (sent, frames) = (sent.clone(), frames.clone());
        Arc::new(move |envelope| {
            let Envelope::PtyData { id: 7, bytes, .. } = envelope else {
                panic!("only data, for its own id");
            };
            assert!(bytes.len() <= PTY_CHUNK);
            sent.fetch_add(bytes.len() as u64, Ordering::SeqCst);
            frames.fetch_add(1, Ordering::SeqCst);
        })
    };
    let pty = fake_pty(7, emit);
    let pumping = {
        let pty = pty.clone();
        thread::spawn(move || pump(Flood, &pty))
    };
    assert_eq!(settle(&sent), PTY_WINDOW, "stops with a full window");
    assert_eq!(frames.load(Ordering::SeqCst), PTY_WINDOW / PTY_CHUNK as u64);
    pty.window.credit(3 * PTY_CHUNK as u64);
    assert_eq!(settle(&sent), PTY_WINDOW + 3 * PTY_CHUNK as u64);
    pty.window.end();
    pumping.join().unwrap();
    assert_eq!(
        sent.load(Ordering::SeqCst),
        PTY_WINDOW + 3 * PTY_CHUNK as u64
    );
}

#[test]
fn nothing_is_sent_after_the_exit() {
    let emit: Emit = Arc::new(|envelope| panic!("sent {envelope:?} after the exit"));
    let pty = fake_pty(1, emit);
    *pty.ended.lock().unwrap() = true;
    pump(Flood, &pty);
}
