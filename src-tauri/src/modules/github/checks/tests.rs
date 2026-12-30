use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::Barrier;

pub(crate) struct Fake {
    pub states: Mutex<BTreeMap<u32, State>>,
    pub reads: AtomicUsize,
    pub changed: AtomicBool,
    pub unknown: AtomicBool,
    pub head: Mutex<String>,
    pub blocked: Option<Barrier>,
}

impl Default for Fake {
    fn default() -> Self {
        Self {
            states: Mutex::new(BTreeMap::from([(12, State::Open), (13, State::Merged)])),
            reads: AtomicUsize::new(0),
            changed: AtomicBool::new(false),
            unknown: AtomicBool::new(false),
            head: Mutex::new("a".repeat(40)),
            blocked: None,
        }
    }
}

impl Source for Fake {
    fn repository(&self, _: &Scope) -> Option<GithubRepo> {
        (!self.unknown.load(SeqCst)).then(|| GithubRepo {
            host: "github.com".into(),
            owner: "o".into(),
            name: "r".into(),
        })
    }
    fn current(&self, _: &Scope, _: &GithubRepo) -> bool {
        !self.changed.load(SeqCst)
    }
    fn read(&self, _: &GithubRepo, number: u32) -> Option<Seen> {
        self.reads.fetch_add(1, SeqCst);
        if let Some(barrier) = &self.blocked {
            barrier.wait();
        }
        Some(Seen {
            number,
            state: *self.states.lock().unwrap().get(&number)?,
            head: self.head.lock().unwrap().clone(),
            checks: Some(Checks::Passed),
        })
    }
}

pub(crate) fn read(source: &Fake, request: Request, only: Option<&str>) -> Result<Batch, String> {
    POOL.check(source, request, only)
}

pub(crate) fn request(space: &str) -> Request {
    Request {
        scope: Scope {
            workspace: "synthetic".into(),
            root: "/work".into(),
            space: space.into(),
            activation: 1,
        },
        task: 5,
        revision: 1,
        links: vec!["#12".into(), "#13".into()],
    }
}

#[test]
fn all_pulls_are_checked_in_either_order_even_after_a_previous_merge() {
    let fake = Fake::default();
    let pool = Pool::default();
    let mut request = request("both");
    for state in [
        State::Open,
        State::Draft,
        State::Closed,
        State::Merged,
        State::Open,
    ] {
        fake.states.lock().unwrap().insert(12, state);
        for _ in 0..2 {
            request.links.reverse();
            let batch = pool.check(&fake, request.clone(), None).unwrap();
            assert_eq!(batch.rows.len(), 2);
            let result = batch.permit();
            assert_eq!(result.is_ok(), state == State::Merged);
            if let Err(message) = result {
                assert!(message.starts_with("task_held: pull request #12"))
            }
        }
    }
    assert_eq!(fake.reads.load(SeqCst), 20);
}

#[test]
fn aliases_are_one_read_and_other_repositories_are_not_targets() {
    let fake = Fake::default();
    let pool = Pool::default();
    let mut request = request("alias");
    request.links = vec![
        "https://github.com/O/R/pull/12".into(),
        "#12".into(),
        "https://github.com/other/r/pull/12".into(),
        "abcdef0".into(),
    ];
    let batch = pool.check(&fake, request.clone(), None).unwrap();
    assert_eq!(batch.rows.len(), 1);
    for invalid in ["#13", "abcdef0", "https://github.com/other/r/pull/12"] {
        assert!(pool.check(&fake, request.clone(), Some(invalid)).is_err())
    }
    assert_eq!(fake.reads.load(SeqCst), 1);
    request.links.drain(0..2);
    assert!(pool
        .check(&fake, request.clone(), None)
        .unwrap()
        .permit()
        .is_ok());
    fake.unknown.store(true, SeqCst);
    assert!(pool.check(&fake, request, None).unwrap().permit().is_err());
    assert_eq!(fake.reads.load(SeqCst), 1);
}

#[test]
fn late_completion_cannot_overwrite_a_newer_generation_or_cross_spaces() {
    let pool = Pool::default();
    let source = Fake::default();
    let read = |space| pool.check(&source, request(space), Some("#12")).unwrap();
    let a = read("one");
    let other = read("two");
    assert!(pool.current(&a));
    *source.head.lock().unwrap() = "b".repeat(40);
    let b = read("one");
    assert!(!pool.current(&a) && pool.current(&b) && pool.current(&other));
    assert!(b.rows[0].seen.as_ref().unwrap().head.starts_with('b'));
    drop(b);
    assert!(!pool.current(&a));
    source.changed.store(true, SeqCst);
    assert!(pool.check(&source, request("one"), None).is_err());
}

#[test]
fn refresh_timer_and_done_join_only_an_active_read() {
    let pool = Pool::default();
    let fake = Fake {
        blocked: Some(Barrier::new(2)),
        ..Default::default()
    };
    let mut input = request("shared");
    input.links.truncate(1);
    std::thread::scope(|scope| {
        let calls = [Some("#12"), Some("#12"), None].map(|only| {
            let (pool, fake, input) = (&pool, &fake, input.clone());
            scope.spawn(move || pool.check(fake, input, only).unwrap())
        });
        let start = Instant::now();
        let joined = loop {
            if pool
                .active
                .lock()
                .unwrap()
                .values()
                .any(|weak| weak.strong_count() == 3)
            {
                break true;
            }
            if start.elapsed() > Duration::from_secs(5) {
                break false;
            }
            std::thread::yield_now();
        };
        fake.blocked.as_ref().unwrap().wait();
        assert!(joined);
        for call in calls {
            let batch = call.join().unwrap();
            assert!(pool.current(&batch));
            assert_eq!(batch.rows[0].seen.as_ref().unwrap().state, State::Open);
        }
    });
    assert_eq!(fake.reads.load(SeqCst), 1);
}

#[test]
fn missing_data_oversized_batches_and_timeout_never_pass() {
    let fake = Fake::default();
    let pool = Pool::default();
    let mut input = request("bound");
    input.links = (1..=11).map(|n| format!("#{n}")).collect();
    assert!(pool.check(&fake, input.clone(), None).is_err());
    assert_eq!(fake.reads.load(SeqCst), 0);
    input.links = vec!["#14".into()];
    assert!(pool
        .check(&fake, input.clone(), None)
        .unwrap()
        .permit()
        .is_err());
    input.links = vec!["#13".into()];
    let mut batch = pool.check(&fake, input, None).unwrap();
    batch.started -= LIMIT;
    assert!(batch.permit().is_err());
}

pub(crate) fn joined(scope: &Scope, number: u32, count: usize) -> bool {
    POOL.active
        .lock()
        .unwrap()
        .get(&(scope.clone(), number))
        .is_some_and(|weak| weak.strong_count() == count)
}
