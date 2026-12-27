use super::*;

#[test]
fn legacy_needs_review_and_conflicts_never_overwrite() {
    let temp = tempfile::tempdir().unwrap();
    let d = temp.path();
    disk::write(d.join("notes.md"), "old preference").unwrap();
    let doc = Document::load(d, "index").unwrap();
    assert!(doc.legacy);
    assert!(!notes(d).unwrap().contains("old preference"));
    disk::write(d.join("notes.md"), "revised").unwrap();
    assert!(matches!(doc.save(d,"edited"),Err(e) if e==CONFLICT));
    let doc = Document::load(d, "index")
        .unwrap()
        .save(d, "- 2024-01-02 revised\nnewest")
        .unwrap();
    assert!(!doc.legacy);
    assert!(doc.text.ends_with("- 2024-01-02 revised\n"));
    assert!(!d.join("notes.md").exists());
    assert!(doc.save(d, "").unwrap().text.is_empty());
    assert!(Document::load(d, "index").unwrap().text.is_empty());
}

#[test]
fn escaped_budget_counts_complete_omitted_lines() {
    let temp = tempfile::tempdir().unwrap();
    let d = temp.path();
    for value in ["x", "😀\"\\"] {
        let lines = (0..217)
            .map(|i| format!("- {value}{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        disk::write(d.join("MEMORY.md"), lines).unwrap();
        let s = notes(d).unwrap();
        let kept = s.lines().filter(|s| s.starts_with("- ")).count();
        assert!(kept <= 200);
        if value == "x" {
            assert_eq!(kept, 200)
        }
        assert!(s.ends_with(&format!("[{} lines omitted]", 217 - kept)));
        assert!(serde_json::to_string(&s).unwrap().len() < 2900);
    }
}

#[test]
fn secret_values_never_return_or_persist() {
    let temp = tempfile::tempdir().unwrap();
    let d = temp.path();
    for name in ["instructions", "index", "topic"] {
        let doc = Document::load(d, name).unwrap();
        for text in [
            "api_key = abc",
            "sk-test123456789",
            "Bearer abc",
            "-----BEGIN RSA PRIVATE KEY-----",
            "https://u:p@test.invalid",
            "token: value",
            "ghp_123456789",
        ] {
            assert!(matches!(doc.save(d,text),Err(e) if e=="memory_secret"));
            assert_eq!(disk::read_dir(d).unwrap().count(), 0);
        }
    }
    disk::write(d.join("MEMORY.md"), "password=abc").unwrap();
    assert_eq!(notes(d).unwrap_err(), "memory_secret");
}

#[test]
fn topics_are_bounded_private_and_archived() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("w");
    let key = SpaceKey {
        id: "s".into(),
        root: "r".into(),
    };
    let d = journal::directory(&workspace, &key).unwrap();
    let h = journal::open(&workspace, &key).unwrap();
    for bad in ["../escape", "/abs", "a.md", "a/b", "a\\b", "con", "NUL", ""] {
        assert!(Document::load(&d, bad).is_err())
    }
    for i in 0..TOPICS {
        Document::load(&d, &format!("t{i}"))
            .unwrap()
            .save(&d, "long note")
            .unwrap();
    }
    assert!(Document::load(&d, "extra")
        .unwrap()
        .save(&d, "next")
        .is_err());
    assert!(Document::load(&d, "t1")
        .unwrap()
        .save(&d, &"x".repeat(8193))
        .is_err());
    assert!(Document::load(&d, "instructions")
        .unwrap()
        .save(&d, &"x".repeat(2049))
        .is_err());
    assert!(!notes(&d).unwrap().contains("long note"));
    Document::load(&d, "t1").unwrap().save(&d, "").unwrap();
    assert_eq!(topics(&d).unwrap().len(), 15);
    drop(h);
    let archive = journal::archive(&workspace, &key, temp.path()).unwrap();
    assert_eq!(
        disk::read_to_string(archive.join("memory/t2.md")).unwrap(),
        "long note"
    );
    journal::remove(&workspace, &key).unwrap();
    assert!(!d.exists());
}

#[cfg(unix)]
#[test]
fn links_cannot_escape() {
    let temp = tempfile::tempdir().unwrap();
    let d = temp.path();
    disk::write(d.join("target"), "private").unwrap();
    disk::hard_link(d.join("target"), d.join("MEMORY.md")).unwrap();
    std::os::unix::fs::symlink(d.join("target"), d.join("SOUL.md")).unwrap();
    std::os::unix::fs::symlink(d, d.join("memory")).unwrap();
    for name in ["index", "instructions", "topic"] {
        assert!(Document::load(d, name).is_err())
    }
}

#[test]
fn externally_added_secrets_are_not_archived() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("w");
    let key = SpaceKey {
        id: "s".into(),
        root: "r".into(),
    };
    let _handle = journal::open(&workspace, &key).unwrap();
    let dir = journal::directory(&workspace, &key).unwrap();
    disk::write(dir.join("SOUL.md"), "password=synthetic").unwrap();
    assert!(journal::archive(&workspace, &key, temp.path()).is_err());
}

#[test]
fn freebuff_snapshot_is_space_scoped_and_excludes_unreviewed_notes() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    let mut space = SpaceKey {
        id: "a".into(),
        root: "/example".into(),
    };
    let dir = journal::directory(&workspace, &space).unwrap();
    disk::create_dir(&dir).unwrap();
    disk::write(dir.join("notes.md"), "unreviewed").unwrap();
    assert!(!freebuff_snapshot(&workspace, &space)
        .unwrap()
        .contains("unreviewed"));
    Document::load(&dir, "index")
        .unwrap()
        .save(&dir, "Reviewed summary")
        .unwrap();
    assert!(freebuff_snapshot(&workspace, &space)
        .unwrap()
        .contains("Reviewed summary"));
    space.root = "/different".into();
    assert!(freebuff_snapshot(&workspace, &space).unwrap().is_empty());
}
