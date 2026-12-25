use super::*;
use crate::modules::workspace::WorkspaceRegistry;
use std::sync::Mutex;

struct TestHost {
    registry: WorkspaceRegistry,
    notes: Mutex<Vec<String>>,
}

impl TestHost {
    fn new() -> Self {
        Self {
            registry: WorkspaceRegistry::default(),
            notes: Mutex::new(Vec::new()),
        }
    }

    fn authorize(&self, dir: &Path) {
        self.registry.authorize(dir).unwrap();
    }

    fn notes(&self) -> Vec<String> {
        self.notes.lock().unwrap().clone()
    }
}

impl TransferHost for TestHost {
    fn resolve_root(&self, workspace: &WorkspaceEnv, dest_dir: &str) -> Result<String, String> {
        let ws = backend_for(workspace);
        resolve_authorized_root(&*ws, dest_dir, &self.registry)
    }

    fn note_changed(&self, _workspace: &WorkspaceEnv, path: &str) {
        self.notes.lock().unwrap().push(path.to_string());
    }
}

struct Fixture {
    _staging: tempfile::TempDir,
    dest: tempfile::TempDir,
    host: Arc<TestHost>,
    state: UploadState,
}

fn fixture() -> Fixture {
    let staging = tempfile::tempdir().unwrap();
    let dest = tempfile::tempdir().unwrap();
    let host = Arc::new(TestHost::new());
    host.authorize(dest.path());
    let state = UploadState::new(staging.path().join("web-uploads"), host.clone());
    Fixture {
        _staging: staging,
        dest,
        host,
        state,
    }
}

fn path_string(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn owner() -> Owner {
    Owner {
        device: "dev-1".into(),
        session: "sess-1".into(),
    }
}

fn begin_request(dest: &Path, files: &[(&str, u64)], dirs: &[&str]) -> BeginRequest {
    BeginRequest {
        session: "sess-1".into(),
        dest_dir: path_string(dest),
        workspace: WorkspaceEnv::Local,
        conflict: Conflict::Rename,
        files: files
            .iter()
            .map(|(path, size)| BeginFile {
                path: (*path).into(),
                size: *size,
            })
            .collect(),
        dirs: dirs.iter().map(|dir| (*dir).to_string()).collect(),
    }
}

#[test]
fn two_files_and_an_empty_folder_land_after_finish() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(
                fixture.dest.path(),
                &[("a.txt", 3), ("nested/b.txt", 2)],
                &["empty/deeper"],
            ),
            owner(),
            now,
        )
        .unwrap();
    assert_eq!(begun.chunk_size, UPLOAD_CHUNK_BYTES);

    let id = &begun.upload_id;
    fixture
        .state
        .write_chunk(id, "dev-1", 0, 0, b"abc", now)
        .unwrap();
    fixture
        .state
        .write_chunk(id, "dev-1", 1, 0, b"de", now)
        .unwrap();
    let entries = fixture.state.finish(id, "dev-1").unwrap();

    assert_eq!(
        std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
        b"abc"
    );
    assert_eq!(
        std::fs::read(fixture.dest.path().join("nested/b.txt")).unwrap(),
        b"de"
    );
    assert!(fixture.dest.path().join("empty/deeper").is_dir());
    assert_eq!(entries.len(), 3);
    assert_eq!(fixture.state.len(), 0);
    assert!(!stored_path_exists(&fixture, id));
    assert_eq!(fixture.host.notes().len(), 3);
}

#[test]
fn bytes_a_failed_write_left_behind_never_reach_the_file() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 6)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    fixture
        .state
        .write_chunk(id, "dev-1", 0, 0, b"abc", now)
        .unwrap();
    // A write that failed halfway left junk past the acknowledged size.
    let staged = fixture
        ._staging
        .path()
        .join("web-uploads")
        .join(id)
        .join("a.txt");
    std::fs::OpenOptions::new()
        .append(true)
        .open(&staged)
        .unwrap()
        .write_all(b"JUNK")
        .unwrap();
    // The retry at the acknowledged offset cuts it off.
    fixture
        .state
        .write_chunk(id, "dev-1", 0, 3, b"def", now)
        .unwrap();
    fixture.state.finish(id, "dev-1").unwrap();
    assert_eq!(
        std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
        b"abcdef"
    );
}

#[test]
fn a_begin_without_a_workspace_means_the_local_one() {
    let request: BeginRequest = serde_json::from_str(
        r#"{"session":"s","destDir":"/tmp","files":[{"path":"a.txt","size":1}]}"#,
    )
    .unwrap();
    assert_eq!(request.workspace, WorkspaceEnv::default());
    assert_eq!(request.conflict, Conflict::Rename);
}

fn stored_path_exists(fixture: &Fixture, id: &str) -> bool {
    // The staging folder is gone once finish removed it.
    fixture
        ._staging
        .path()
        .join("web-uploads")
        .join(id)
        .exists()
}

#[test]
fn a_clash_keeps_both_and_leaves_the_original_alone() {
    let fixture = fixture();
    std::fs::write(fixture.dest.path().join("a.txt"), b"original").unwrap();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 3)], &[]),
            owner(),
            now,
        )
        .unwrap();
    fixture
        .state
        .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"new", now)
        .unwrap();
    let entries = fixture.state.finish(&begun.upload_id, "dev-1").unwrap();

    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "a copy.txt");
    assert_eq!(
        std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
        b"original"
    );
    assert_eq!(
        std::fs::read(fixture.dest.path().join("a copy.txt")).unwrap(),
        b"new"
    );
}

#[test]
fn fail_never_replaces_an_existing_entry() {
    let fixture = fixture();
    std::fs::write(fixture.dest.path().join("a.txt"), b"original").unwrap();
    let now = Instant::now();
    let mut request = begin_request(fixture.dest.path(), &[("a.txt", 3)], &[]);
    request.conflict = Conflict::Fail;
    let begun = fixture.state.begin(request, owner(), now).unwrap();
    fixture
        .state
        .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"new", now)
        .unwrap();
    assert!(fixture.state.finish(&begun.upload_id, "dev-1").is_err());
    assert_eq!(
        std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
        b"original"
    );
}

#[test]
fn a_chunk_at_the_wrong_offset_reports_what_was_received() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 10)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    assert_eq!(
        fixture.state.write_chunk(id, "dev-1", 0, 0, b"abcde", now),
        Ok(5)
    );
    assert_eq!(
        fixture.state.write_chunk(id, "dev-1", 0, 0, b"abcde", now),
        Err(UploadError::Conflict { received: 5 })
    );
    // A duplicate of an acknowledged chunk leaves the file as it was.
    assert_eq!(
        fixture.state.write_chunk(id, "dev-1", 0, 7, b"xyz", now),
        Err(UploadError::Conflict { received: 5 })
    );
    // Resuming where the host is appends the rest.
    fixture
        .state
        .write_chunk(id, "dev-1", 0, 5, b"fghij", now)
        .unwrap();
}

#[test]
fn a_chunk_past_the_declared_size_is_refused() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 4)], &[]),
            owner(),
            now,
        )
        .unwrap();
    assert!(matches!(
        fixture
            .state
            .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"too long", now),
        Err(UploadError::TooLarge(_))
    ));
}

#[test]
fn an_incomplete_finish_is_refused_and_keeps_the_upload() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 4)], &[]),
            owner(),
            now,
        )
        .unwrap();
    fixture
        .state
        .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"ab", now)
        .unwrap();
    assert!(matches!(
        fixture.state.finish(&begun.upload_id, "dev-1"),
        Err(UploadError::BadRequest(_))
    ));
    assert_eq!(fixture.state.len(), 1);
    assert!(stored_path_exists(&fixture, &begun.upload_id));
    assert!(!fixture.dest.path().join("a.txt").exists());
}

#[test]
fn abort_and_sweep_remove_the_staging_folder() {
    let fixture = fixture();
    let now = Instant::now();
    let first = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
            owner(),
            now,
        )
        .unwrap();
    fixture.state.abort(&first.upload_id, "dev-1").unwrap();
    assert!(!stored_path_exists(&fixture, &first.upload_id));
    assert!(matches!(
        fixture.state.abort(&first.upload_id, "dev-1"),
        Err(UploadError::NotFound)
    ));

    let second = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("b.txt", 1)], &[]),
            owner(),
            now,
        )
        .unwrap();
    fixture.state.sweep(now + UPLOAD_IDLE_TIMEOUT);
    assert!(!stored_path_exists(&fixture, &second.upload_id));
    assert_eq!(fixture.state.len(), 0);
}

#[test]
fn an_upload_outlives_its_page_session() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
            owner(),
            now,
        )
        .unwrap();
    // The page that began it is gone (another tab replaced its session);
    // only idleness ends an upload.
    fixture.state.sweep(now + Duration::from_secs(60));
    assert_eq!(fixture.state.len(), 1);
    fixture
        .state
        .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"x", now)
        .unwrap();
    fixture.state.finish(&begun.upload_id, "dev-1").unwrap();
}

#[test]
fn another_device_may_not_write_or_finish_an_upload() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
            owner(),
            now,
        )
        .unwrap();
    assert_eq!(
        fixture
            .state
            .write_chunk(&begun.upload_id, "dev-2", 0, 0, b"x", now),
        Err(UploadError::NotFound)
    );
    assert_eq!(
        fixture.state.finish(&begun.upload_id, "dev-2"),
        Err(UploadError::NotFound)
    );
    assert_eq!(
        fixture.state.abort(&begun.upload_id, "dev-2"),
        Err(UploadError::NotFound)
    );
    // The owner can still use it.
    fixture
        .state
        .write_chunk(&begun.upload_id, "dev-1", 0, 0, b"x", now)
        .unwrap();
}

#[test]
fn the_file_and_byte_caps_are_refused_at_begin() {
    let fixture = fixture();
    let now = Instant::now();
    let too_many: Vec<BeginFile> = (0..=MAX_UPLOAD_FILES)
        .map(|index| BeginFile {
            path: format!("f{index}.txt"),
            size: 0,
        })
        .collect();
    let mut request = begin_request(fixture.dest.path(), &[], &[]);
    request.files = too_many;
    assert!(matches!(
        fixture.state.begin(request, owner(), now),
        Err(UploadError::TooLarge(_))
    ));

    let two_large = vec![
        BeginFile {
            path: "a.bin".into(),
            size: MAX_UPLOAD_TOTAL_BYTES / 2 + 1,
        },
        BeginFile {
            path: "b.bin".into(),
            size: MAX_UPLOAD_TOTAL_BYTES / 2 + 1,
        },
    ];
    let mut request = begin_request(fixture.dest.path(), &[], &[]);
    request.files = two_large;
    assert!(matches!(
        fixture.state.begin(request, owner(), now),
        Err(UploadError::TooLarge(_))
    ));
    assert_eq!(fixture.state.len(), 0);
}

#[test]
fn bad_paths_are_refused_and_nothing_is_staged() {
    let fixture = fixture();
    for path in ["../escape.txt", "/etc/passwd", "a//b", "a/./b", ""] {
        let request = begin_request(fixture.dest.path(), &[(path, 1)], &[]);
        assert!(
            matches!(
                fixture.state.begin(request, owner(), Instant::now()),
                Err(UploadError::BadRequest(_))
            ),
            "{path:?} should be refused"
        );
    }
    let duplicate = begin_request(fixture.dest.path(), &[("a.txt", 1), ("a.txt", 1)], &[]);
    assert!(matches!(
        fixture.state.begin(duplicate, owner(), Instant::now()),
        Err(UploadError::BadRequest(_))
    ));
    let file_and_folder = begin_request(fixture.dest.path(), &[("a/b.txt", 1)], &["a/b.txt"]);
    assert!(matches!(
        fixture
            .state
            .begin(file_and_folder, owner(), Instant::now()),
        Err(UploadError::BadRequest(_))
    ));
}

#[test]
fn an_unauthorized_destination_is_refused() {
    let fixture = fixture();
    let outside = tempfile::tempdir().unwrap();
    let request = begin_request(outside.path(), &[("a.txt", 1)], &[]);
    assert!(matches!(
        fixture.state.begin(request, owner(), Instant::now()),
        Err(UploadError::Forbidden(_))
    ));
    assert_eq!(fixture.state.len(), 0);
}

#[test]
fn clear_all_removes_uploads_and_a_previous_runs_leftovers() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let leftover = fixture._staging.path().join("web-uploads").join("old-run");
    std::fs::create_dir_all(leftover.join("nest")).unwrap();
    std::fs::write(leftover.join("nest/file.txt"), b"x").unwrap();

    fixture.state.clear_all();
    assert_eq!(fixture.state.len(), 0);
    assert!(!stored_path_exists(&fixture, &begun.upload_id));
    assert!(!leftover.exists());
}
fn batch_file(index: usize, received: u64) -> BatchFileResult {
    BatchFileResult { index, received }
}

fn assert_batch_complete(outcome: BatchOutcome, expected: &[BatchFileResult]) {
    match outcome {
        BatchOutcome::Complete(files) => assert_eq!(files, expected),
        BatchOutcome::Partial(files) => panic!("batch reported partial: {files:?}"),
    }
}

#[test]
fn a_batch_writes_several_files_byte_exact_and_finish_imports_them() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 5), ("b.txt", 3)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    assert_eq!(begun.batch_max_files, MAX_BATCH_FILES);
    let expected = [batch_file(0, 5), batch_file(1, 3)];
    let outcome = fixture
        .state
        .write_batch(id, "dev-1", &[0, 1], b"helloend", now)
        .unwrap();
    assert_batch_complete(outcome, &expected);
    let staged_root = fixture._staging.path().join("web-uploads").join(id);
    assert_eq!(std::fs::read(staged_root.join("a.txt")).unwrap(), b"hello");
    assert_eq!(std::fs::read(staged_root.join("b.txt")).unwrap(), b"end");
    // A retried batch is idempotent: it rewrites nothing.
    let before_a = std::fs::read(staged_root.join("a.txt")).unwrap();
    let before_b = std::fs::read(staged_root.join("b.txt")).unwrap();
    let outcome = fixture
        .state
        .write_batch(id, "dev-1", &[0, 1], b"helloend", now)
        .unwrap();
    assert_batch_complete(outcome, &expected);
    assert_eq!(std::fs::read(staged_root.join("a.txt")).unwrap(), before_a);
    assert_eq!(std::fs::read(staged_root.join("b.txt")).unwrap(), before_b);
    // finish imports the files.
    let entries = fixture.state.finish(id, "dev-1").unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        std::fs::read(fixture.dest.path().join("a.txt")).unwrap(),
        b"hello"
    );
    assert_eq!(
        std::fs::read(fixture.dest.path().join("b.txt")).unwrap(),
        b"end"
    );
}

#[test]
fn a_batch_with_a_wrong_body_length_is_refused_and_writes_nothing() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 5), ("b.txt", 3)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    match fixture
        .state
        .write_batch(id, "dev-1", &[0, 1], b"hello", now)
    {
        Err(UploadError::BadRequest(_)) => {}
        other => panic!("expected BadRequest, got {other:?}"),
    }
    let staged_root = fixture._staging.path().join("web-uploads").join(id);
    assert_eq!(
        std::fs::metadata(staged_root.join("a.txt")).unwrap().len(),
        0
    );
    assert_eq!(
        std::fs::metadata(staged_root.join("b.txt")).unwrap().len(),
        0
    );
}

#[test]
fn a_batch_with_bad_indices_is_refused() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 5), ("b.txt", 3)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    match fixture
        .state
        .write_batch(id, "dev-1", &[1, 0], b"helloend", now)
    {
        Err(UploadError::BadRequest(_)) => {}
        other => panic!("expected BadRequest, got {other:?}"),
    }
    match fixture
        .state
        .write_batch(id, "dev-1", &[0, 0], b"helloend", now)
    {
        Err(UploadError::BadRequest(_)) => {}
        other => panic!("expected BadRequest, got {other:?}"),
    }
    match fixture.state.write_batch(id, "dev-1", &[5], b"hello", now) {
        Err(UploadError::BadRequest(_)) => {}
        other => panic!("expected BadRequest, got {other:?}"),
    }
    let too_many: Vec<usize> = (0..=MAX_BATCH_FILES).collect();
    match fixture.state.write_batch(id, "dev-1", &too_many, &[], now) {
        Err(UploadError::TooLarge(_)) => {}
        other => panic!("expected TooLarge, got {other:?}"),
    }
}

#[test]
fn a_batch_over_the_chunk_cap_is_refused() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(
                fixture.dest.path(),
                &[("a.bin", 5 * 1024 * 1024), ("b.bin", 5 * 1024 * 1024)],
                &[],
            ),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    let bytes = vec![0u8; 10 * 1024 * 1024];
    match fixture.state.write_batch(id, "dev-1", &[0, 1], &bytes, now) {
        Err(UploadError::TooLarge(_)) => {}
        other => panic!("expected TooLarge, got {other:?}"),
    }
    // The cap is checked before the body length: a wrong-length
    // body is still TooLarge when the declared sum exceeds the cap.
    match fixture.state.write_batch(id, "dev-1", &[0, 1], &[], now) {
        Err(UploadError::TooLarge(_)) => {}
        other => panic!("expected TooLarge, got {other:?}"),
    }
}

#[test]
fn a_batch_with_a_partial_file_or_a_writing_file_is_refused_with_the_file_list() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 4), ("b.txt", 4)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    fixture
        .state
        .write_chunk(id, "dev-1", 0, 0, b"ab", now)
        .unwrap();
    match fixture
        .state
        .write_batch(id, "dev-1", &[0, 1], b"abcdefgh", now)
    {
        Err(UploadError::BatchConflict { files }) => {
            assert_eq!(files, vec![batch_file(0, 2)]);
        }
        other => panic!("expected BatchConflict, got {other:?}"),
    }
    {
        let mut guard = fixture.state.uploads.lock().unwrap();
        let upload = guard.get_mut(id).unwrap();
        upload.files[1].writing = true;
    }
    match fixture.state.write_batch(id, "dev-1", &[1], b"abcd", now) {
        Err(UploadError::BatchConflict { files }) => {
            assert_eq!(files, vec![batch_file(1, 0)]);
        }
        other => panic!("expected BatchConflict, got {other:?}"),
    }
}

#[test]
fn another_device_may_not_write_a_batch() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("a.txt", 1)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    match fixture.state.write_batch(id, "dev-2", &[0], b"x", now) {
        Err(UploadError::NotFound) => {}
        other => panic!("expected NotFound, got {other:?}"),
    }
}

#[test]
fn a_batch_of_zero_size_files_writes_nothing_and_is_complete() {
    let fixture = fixture();
    let now = Instant::now();
    let begun = fixture
        .state
        .begin(
            begin_request(fixture.dest.path(), &[("empty.txt", 0)], &[]),
            owner(),
            now,
        )
        .unwrap();
    let id = &begun.upload_id;
    let outcome = fixture
        .state
        .write_batch(id, "dev-1", &[0], b"", now)
        .unwrap();
    assert_batch_complete(outcome, &[batch_file(0, 0)]);
}
