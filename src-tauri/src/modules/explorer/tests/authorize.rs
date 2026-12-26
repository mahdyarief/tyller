use super::*;

/// A root opened the way `explorer_open` does it: the page sends the shown
/// path of an authorized folder.
fn open(shown: &str, registry: &WorkspaceRegistry) -> Root {
    let canonical = canonical_root(shown, &WorkspaceEnv::Local, registry).unwrap();
    Root::new(
        "1".into(),
        "test".into(),
        shown.into(),
        canonical,
        WorkspaceEnv::Local,
        Explorer::new(shown.into(), Preferences::default()),
    )
}

/// `project/src/main.rs` and a sibling `project-other`, with only `project`
/// authorized. Returns the shown path of the folder that holds both.
fn fixture() -> (tempfile::TempDir, String, WorkspaceRegistry) {
    let temp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(temp.path().join("project/src")).unwrap();
    std::fs::write(temp.path().join("project/src/main.rs"), "").unwrap();
    std::fs::create_dir(temp.path().join("project-other")).unwrap();
    let shown = to_canon(temp.path().canonicalize().unwrap());
    let registry = WorkspaceRegistry::default();
    registry
        .authorize_in(&WorkspaceEnv::Local, &format!("{shown}/project"))
        .unwrap();
    (temp, shown, registry)
}

fn names(root: &Root, registry: &WorkspaceRegistry, dir: &str) -> Vec<String> {
    let dir = root.authorize_dir(registry, dir).unwrap();
    fs::tree::read_dir_unsorted(&dir, true, false)
        .unwrap()
        .into_iter()
        .map(|entry| entry.name)
        .collect()
}

#[test]
fn an_opened_root_lists_itself_and_its_subfolders() {
    let (_temp, shown, registry) = fixture();
    let root = open(&format!("{shown}/project"), &registry);
    assert_eq!(names(&root, &registry, &root.display), ["src"]);
    let src = format!("{}/src", root.display);
    assert_eq!(names(&root, &registry, &src), ["main.rs"]);
}

#[test]
fn an_opened_root_creates_copies_and_renames() {
    let (_temp, shown, registry) = fixture();
    let root = open(&format!("{shown}/project"), &registry);
    let src = format!("{}/src", root.display);
    assert_eq!(create_ancestor(&root, &format!("{src}/new")).unwrap(), src);
    let file = root.check_path(&format!("{src}/main.rs")).unwrap();
    assert_eq!(
        clipboard_entry(&file, &root.canonical).unwrap(),
        format!("{src}/main.rs")
    );
    let renamed = root.check_path(&format!("{src}/lib.rs")).unwrap();
    assert_eq!(
        fs_move_impl_path(&file, &renamed, &root.canonical, None, &root.workspace).unwrap(),
        FsMoveResult::Moved
    );
    assert_eq!(names(&root, &registry, &src), ["lib.rs"]);
}

#[test]
fn an_opened_root_refuses_everything_outside_it() {
    let (_temp, shown, registry) = fixture();
    let root = open(&format!("{shown}/project"), &registry);
    // Authorized on its own, so only the explorer root can refuse it.
    registry
        .authorize_in(&WorkspaceEnv::Local, &format!("{shown}/project-other"))
        .unwrap();
    for outside in [
        shown.clone(),
        format!("{shown}/project-other"),
        format!("{}/../project-other", root.display),
    ] {
        assert!(
            root.authorize_dir(&registry, &outside).is_err(),
            "{outside}"
        );
    }
    assert!(root
        .authorize_dir(&WorkspaceRegistry::default(), &root.display)
        .is_err());
    let unknown = WorkspaceRegistry::default();
    assert!(canonical_root(&root.display, &WorkspaceEnv::Local, &unknown).is_err());
}

/// A directory link anyone may make: a symlink, or a junction on Windows.
fn link_dir(target: &str, link: &str) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    assert!(std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link, target].map(|path| path.replace('/', "\\")))
        .status()
        .unwrap()
        .success());
}

#[test]
fn a_linked_root_opens_and_a_link_out_of_it_is_refused() {
    let (_temp, shown, registry) = fixture();
    link_dir(&format!("{shown}/project"), &format!("{shown}/alias"));
    link_dir(
        &format!("{shown}/project-other"),
        &format!("{shown}/project/out"),
    );
    let root = open(&format!("{shown}/alias"), &registry);
    let src = format!("{}/src", root.display);
    assert_eq!(names(&root, &registry, &src), ["main.rs"]);
    let out = format!("{}/out", root.display);
    assert!(root.authorize_dir(&registry, &out).is_err());
}

/// Drive-letter case, separators and a trailing one do not name another folder.
#[cfg(windows)]
#[test]
fn every_windows_spelling_of_a_root_lists_it() {
    let (_temp, shown, registry) = fixture();
    let project = format!("{shown}/project");
    let lower = project[..1].to_lowercase() + &project[1..];
    for spelling in [
        lower,
        project.to_uppercase(),
        project.replace('/', "\\"),
        format!("{project}/"),
        format!(r"\\?\{}", project.replace('/', "\\")),
    ] {
        let root = open(&spelling, &registry);
        assert_eq!(names(&root, &registry, &project), ["src"], "{spelling}");
    }
}
