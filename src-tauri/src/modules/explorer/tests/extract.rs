use super::*;

fn make_zip(entries: &[(&str, &[u8], Option<u32>)]) -> Vec<u8> {
    use std::io::Write;
    let mut buf = Vec::new();
    {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
        let opts = zip::write::SimpleFileOptions::default();
        for (name, data, mode) in entries {
            let mut o = opts;
            if let Some(m) = mode {
                o = o.unix_permissions(*m);
            }
            w.start_file(*name, o).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap();
    }
    buf
}

#[test]
fn traversal_and_absolute_entries_are_rejected() {
    let dest = tempfile::tempdir().unwrap();
    for bad in ["../evil.txt", "a/../../evil.txt", "/abs.txt", "C:/evil.txt"] {
        let bytes = make_zip(&[(bad, b"x", None)]);
        assert!(unpack(Cursor::new(bytes), dest.path()).is_err(), "{bad}");
    }
}

#[test]
fn symlink_entry_is_rejected() {
    let dest = tempfile::tempdir().unwrap();
    // zip 9.9's writer keeps only permission bits in unix_permissions, so
    // build the symlink entry from a real symlink on disk.
    let target = tempfile::tempdir().unwrap();
    std::fs::write(target.path().join("passwd"), b"root").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(target.path().join("passwd"), target.path().join("link")).unwrap();
    #[cfg(unix)]
    {
        let mut buf = Vec::new();
        {
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            w.add_symlink("link", "/etc/passwd", opts).unwrap();
            w.finish().unwrap();
        }
        assert!(unpack(Cursor::new(buf), dest.path()).is_err());
    }
}

#[test]
fn normal_archive_extracts_and_single_folder_unwraps() {
    let dest = tempfile::tempdir().unwrap();
    let bytes = make_zip(&[("site/index.html", b"<p>hi</p>", None)]);
    unpack(Cursor::new(bytes), dest.path()).unwrap();
    assert_eq!(
        std::fs::read(dest.path().join("site/index.html")).unwrap(),
        b"<p>hi</p>"
    );
    assert_eq!(
        single_folder(dest.path()).unwrap(),
        dest.path().join("site")
    );
}

#[test]
fn folder_name_strips_zip_case_insensitively() {
    assert_eq!(folder_name(Path::new("/x/site.ZIP")), "site");
    assert_eq!(folder_name(Path::new("/x/.zip")), "archive");
    assert_eq!(folder_name(Path::new("/x/a.tar.gz")), "a.tar.gz");
}

#[test]
fn ssh_extract_is_disabled() {
    let reg = WorkspaceRegistry::default();
    let index = FileIndexState::default();
    let ssh = WorkspaceEnv::Ssh {
        host: "example.com".try_into().unwrap(),
    };
    let err = extract_zip("/repo/a.zip", "/repo", &ssh, &reg, &index).unwrap_err();
    assert!(err.contains("SSH"), "{err}");
}
