use super::*;

fn touch(path: &Path) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, b"").unwrap();
}

#[test]
fn a_git_on_path_leads_to_its_bash() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Git");
    touch(&root.join("cmd").join("git.exe"));
    touch(&root.join("bin").join("bash.exe"));
    assert_eq!(
        git_root_of(&root.join("cmd").join("git.exe")),
        Some(root.clone())
    );
    touch(&root.join("mingw64").join("bin").join("git.exe"));
    assert_eq!(
        git_root_of(&root.join("mingw64").join("bin").join("git.exe")),
        Some(root)
    );
}

#[test]
fn a_bash_without_a_git_install_is_not_git_bash() {
    // The WSL launcher: a bash.exe and a git.exe nearby, but no Git root.
    let dir = tempfile::tempdir().unwrap();
    let system32 = dir.path().join("System32");
    touch(&system32.join("bash.exe"));
    touch(&system32.join("git.exe"));
    assert_eq!(git_root_of(&system32.join("git.exe")), None);
}

#[test]
fn msys2_gets_its_default_environment_unless_one_is_set() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("msys64");
    let bash = root.join("usr").join("bin").join("bash.exe");
    touch(&bash);
    assert!(!is_msys2_root(&root));
    assert_eq!(msys2_environment(&bash), None);
    touch(&root.join("msys2.exe"));
    assert!(is_msys2_root(&root));
    if std::env::var_os("MSYSTEM").is_none() {
        assert_eq!(msys2_environment(&bash), Some("UCRT64"));
    }
    // Git's own usr\bin\bash.exe is not MSYS2.
    let git = dir
        .path()
        .join("Git")
        .join("usr")
        .join("bin")
        .join("bash.exe");
    touch(&git);
    assert_eq!(msys2_environment(&git), None);
}

#[test]
fn the_same_shell_is_listed_once() {
    let dir = tempfile::tempdir().unwrap();
    let bash = dir.path().join("bash.exe");
    touch(&bash);
    let row = |name: &str| ShellInfo {
        name: name.into(),
        path: bash.to_string_lossy().into_owned(),
        integrated: true,
    };
    let rows = dedupe_shells(vec![row("Git Bash"), row("MSYS2")]);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].name, "Git Bash");
}
