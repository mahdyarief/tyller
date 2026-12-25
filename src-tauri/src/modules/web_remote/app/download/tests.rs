use super::*;
use std::io::Cursor;
use std::path::Path;
use zip::ZipArchive;

fn local() -> Arc<dyn Workspace> {
    backend_for(&WorkspaceEnv::Local)
}

fn at(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

fn zip_sources(sources: &[(&Path, &str, bool)]) -> Vec<ZipSource> {
    let ws = local();
    sources
        .iter()
        .map(|(path, prefix, dir)| ZipSource {
            // A grant always holds a canonical path; confinement compares
            // spellings exactly.
            path: ws.canonicalize(&at(path)).unwrap(),
            prefix: (*prefix).to_string(),
            dir: *dir,
        })
        .collect()
}

fn names(bytes: &[u8]) -> Vec<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes.to_vec())).unwrap();
    (0..archive.len())
        .map(|index| {
            let entry = archive.by_index(index).unwrap();
            entry.name().unwrap().trim_end_matches('/').to_string()
        })
        .collect()
}

#[test]
fn a_grant_refuses_a_secret_path_and_outside_the_roots() {
    let dir = tempfile::tempdir().unwrap();
    let secret = dir.path().join(".env");
    std::fs::write(&secret, b"secret").unwrap();
    let grants = DownloadGrants::default();
    let now = Instant::now();
    let error = grants
        .grant(&[at(&secret)], &WorkspaceEnv::Local, "d", now)
        .unwrap_err();
    assert!(!error.is_empty());

    let missing = dir.path().join("missing.txt");
    assert!(grants
        .grant(&[at(&missing)], &WorkspaceEnv::Local, "d", now)
        .is_err());
    // Nothing was stored for a refused path.
    assert_eq!(grants.len(), 0);
}

#[test]
fn a_token_only_works_for_its_device_and_until_it_expires() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.ts");
    std::fs::write(&file, b"let x = 1;").unwrap();
    let grants = DownloadGrants::default();
    let now = Instant::now();
    let info = grants
        .grant(&[at(&file)], &WorkspaceEnv::Local, "dev-a", now)
        .unwrap();
    assert_eq!(info.kind, DownloadKind::File);
    assert_eq!(info.name, "a.ts");
    assert!(grants.claim(&info.token, "dev-b", now, true).is_none());
    assert!(grants
        .claim(&info.token, "dev-a", now + DOWNLOAD_TOKEN_TTL, true)
        .is_none());
    // A file token stays usable until it expires.
    assert!(grants.claim(&info.token, "dev-a", now, true).is_some());
    assert!(grants.claim(&info.token, "dev-a", now, true).is_some());
}

#[test]
fn a_started_file_download_can_resume_for_an_hour() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("big.bin");
    std::fs::write(&file, b"0123456789").unwrap();
    let grants = DownloadGrants::default();
    let now = Instant::now();
    let info = grants
        .grant(&[at(&file)], &WorkspaceEnv::Local, "dev-a", now)
        .unwrap();
    // A HEAD probe does not start the download.
    assert!(grants.claim(&info.token, "dev-a", now, false).is_some());
    let started = now + Duration::from_secs(5);
    assert!(grants.claim(&info.token, "dev-a", started, true).is_some());
    // A resume after the grant's 60 s still works, for its device only.
    let later = started + Duration::from_secs(30 * 60);
    assert!(grants.claim(&info.token, "dev-a", later, true).is_some());
    assert!(grants.claim(&info.token, "dev-b", later, true).is_none());
    // The hour counts from the first use and does not slide.
    assert!(grants
        .claim(&info.token, "dev-a", started + DOWNLOAD_RESUME_WINDOW, true)
        .is_none());
}

#[test]
fn an_unused_file_token_still_expires_after_a_minute() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.ts");
    std::fs::write(&file, b"x").unwrap();
    let grants = DownloadGrants::default();
    let now = Instant::now();
    let info = grants
        .grant(&[at(&file)], &WorkspaceEnv::Local, "dev-a", now)
        .unwrap();
    assert!(grants.claim(&info.token, "dev-a", now, false).is_some());
    assert!(grants
        .claim(&info.token, "dev-a", now + DOWNLOAD_TOKEN_TTL, true)
        .is_none());
}

#[test]
fn a_zip_token_is_single_use() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("src");
    std::fs::create_dir(&folder).unwrap();
    let grants = DownloadGrants::default();
    let now = Instant::now();
    let info = grants
        .grant(&[at(&folder)], &WorkspaceEnv::Local, "dev-a", now)
        .unwrap();
    assert_eq!(info.kind, DownloadKind::Zip);
    assert_eq!(info.name, "src.zip");
    assert!(grants.claim(&info.token, "dev-a", now, true).is_some());
    assert!(grants.claim(&info.token, "dev-a", now, true).is_none());
}

#[test]
fn zip_names_follow_the_shared_parent() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("project");
    std::fs::create_dir(&parent).unwrap();
    let a = parent.join("a.txt");
    let b = parent.join("b.txt");
    std::fs::write(&a, b"a").unwrap();
    std::fs::write(&b, b"b").unwrap();
    let grants = DownloadGrants::default();
    let now = Instant::now();
    let info = grants
        .grant(&[at(&a), at(&b)], &WorkspaceEnv::Local, "d", now)
        .unwrap();
    assert_eq!(info.name, "project.zip");
    assert_eq!(info.kind, DownloadKind::Zip);
    assert_eq!(grants.len(), 1);
}

#[test]
fn a_tree_zips_to_exactly_its_files_dirs_and_errors() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("tree");
    std::fs::create_dir_all(root.join("nested")).unwrap();
    std::fs::create_dir_all(root.join("empty")).unwrap();
    std::fs::write(root.join("a.txt"), b"hello hello hello").unwrap();
    std::fs::write(root.join("nested/b.txt"), b"nested").unwrap();
    std::fs::write(root.join("photo.png"), b"not-really-a-png").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc", root.join("outside")).unwrap();

    let mut bytes = Vec::new();
    let sources = zip_sources(&[(&root, "", true)]);
    write_zip(&*local(), &sources, &mut bytes).unwrap();

    let entries = names(&bytes);
    assert_eq!(
        entries,
        vec![
            "a.txt".to_string(),
            "empty".to_string(),
            "nested".to_string(),
            "nested/b.txt".to_string(),
            "photo.png".to_string(),
        ]
    );
    // A symlink is never followed, and nothing was skipped.
    assert!(!entries.iter().any(|name| name == "outside"));
    assert!(!entries.iter().any(|name| name == "_errors.txt"));

    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("a.txt").unwrap(), &mut text).unwrap();
    assert_eq!(text, "hello hello hello");
}

#[test]
fn deflated_text_and_stored_png_round_trip_byte_exact() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("mix");
    std::fs::create_dir(&root).unwrap();
    let text: String = "line of text\n".repeat(500);
    std::fs::write(root.join("notes.txt"), text.as_bytes()).unwrap();
    std::fs::write(root.join("image.png"), b"\x89PNG\r\n\x1a\n fixture").unwrap();

    let mut bytes = Vec::new();
    let sources = zip_sources(&[(&root, "", true)]);
    write_zip(&*local(), &sources, &mut bytes).unwrap();

    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut unzipped = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("notes.txt").unwrap(), &mut unzipped)
        .unwrap();
    assert_eq!(unzipped, text);
    {
        let png = archive.by_name("image.png").unwrap();
        assert_eq!(png.compression(), CompressionMethod::Stored);
        assert_eq!(png.size(), b"\x89PNG\r\n\x1a\n fixture".len() as u64);
    }
    assert_eq!(
        archive.by_name("notes.txt").unwrap().compression(),
        CompressionMethod::Deflated
    );
}

#[test]
fn a_multi_selection_zips_each_prefix() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("src");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("main.ts"), b"export {};").unwrap();
    let file = dir.path().join("README.md");
    std::fs::write(&file, b"readme").unwrap();

    let mut bytes = Vec::new();
    let sources = zip_sources(&[(&folder, "src", true), (&file, "README.md", false)]);
    write_zip(&*local(), &sources, &mut bytes).unwrap();

    let mut entries = names(&bytes);
    entries.sort();
    assert_eq!(
        entries,
        vec![
            "README.md".to_string(),
            "src".to_string(),
            "src/main.ts".to_string()
        ]
    );
}

#[test]
fn dropping_the_receiver_stops_the_walker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("many");
    std::fs::create_dir(&root).unwrap();
    for index in 0..64 {
        std::fs::write(root.join(format!("f{index}.txt")), b"some bytes").unwrap();
    }
    let sources = zip_sources(&[(&root, "", true)]);
    let (tx, rx) = mpsc::channel::<Bytes>(STREAM_SLOTS);
    drop(rx);

    let error = write_zip(&*local(), &sources, ChannelWriter { tx }).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
}

/// 5 GiB of zeros: the entry and the archive need Zip64, and the walker
/// must never hold the file in memory. Run once on a Linux machine (`--ignored`).
#[ignore]
#[test]
fn a_five_gibibyte_file_gets_a_zip64_entry() {
    const SIZE: u64 = 5 * 1024 * 1024 * 1024;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("big");
    std::fs::create_dir(&root).unwrap();
    let file = std::fs::File::create(root.join("big.bin")).unwrap();
    file.set_len(SIZE).unwrap();

    let zip_path = dir.path().join("big.zip");
    let out = std::fs::File::create(&zip_path).unwrap();
    let sources = zip_sources(&[(&root, "", true)]);
    write_zip(&*local(), &sources, out).unwrap();

    let mut archive = ZipArchive::new(std::fs::File::open(&zip_path).unwrap()).unwrap();
    let entry = archive.by_name("big.bin").unwrap();
    assert_eq!(entry.size(), SIZE);
    assert!(entry.size() > u32::MAX as u64);
}

#[cfg(unix)]
#[test]
fn an_unreadable_file_is_skipped_and_listed() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("locked");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("ok.txt"), b"ok").unwrap();
    let locked = root.join("nope.txt");
    std::fs::write(&locked, b"nope").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&locked).is_ok() {
        // Running as root ignores the mode; nothing to prove here.
        return;
    }

    let mut bytes = Vec::new();
    let sources = zip_sources(&[(&root, "", true)]);
    write_zip(&*local(), &sources, &mut bytes).unwrap();
    let entries = names(&bytes);
    assert!(entries.contains(&"ok.txt".to_string()));
    assert!(entries.contains(&"_errors.txt".to_string()));
    assert!(!entries.iter().any(|name| name == "nope.txt"));
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    let mut report = String::new();
    std::io::Read::read_to_string(&mut archive.by_name("_errors.txt").unwrap(), &mut report)
        .unwrap();
    assert!(report.contains("nope.txt"), "{report}");
}

#[test]
fn dropping_the_receiver_ends_the_walk() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("big");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(root.join("a.txt"), vec![b'a'; 1024 * 1024]).unwrap();
    let (tx, rx) = mpsc::channel::<Bytes>(1);
    drop(rx);
    let sources = zip_sources(&[(&root, "", true)]);
    let error = write_zip(&*local(), &sources, ChannelWriter { tx }).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
}

#[test]
fn content_disposition_carries_both_names() {
    let value = content_disposition("Laporan Q3 — final.pdf");
    assert!(value.starts_with("attachment; "));
    assert!(
        value.contains("filename=\"Laporan Q3 _ final.pdf\""),
        "{value}"
    );
    assert!(
        value.contains("filename*=UTF-8''Laporan%20Q3%20%E2%80%94%20final%2Epdf"),
        "{value}"
    );
}
