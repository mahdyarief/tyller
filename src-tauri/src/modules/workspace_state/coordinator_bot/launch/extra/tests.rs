use super::*;
#[test]
fn changed_node_or_module_or_escaping_link_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("package");
    fs::create_dir(&pkg).unwrap();
    let module = pkg.join("cli.js");
    let node = dir.path().join("node");
    fs::write(&node, "js").unwrap();
    fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&module, "app").unwrap();
    let expected = fingerprint(&node, &pkg).unwrap();
    fs::write(&module, "bad").unwrap();
    assert_ne!(fingerprint(&node, &pkg).unwrap(), expected);
    fs::write(&module, "app").unwrap();
    fs::write(&node, "no").unwrap();
    assert_ne!(fingerprint(&node, &pkg).unwrap(), expected);
    std::os::unix::fs::symlink(&node, pkg.join("external")).unwrap();
    assert!(fingerprint(&node, &pkg).is_err());
}
#[test]
#[ignore = "manual installed code-only digest benchmark"]
fn measure_install() {
    for e in super::super::super::registry::entries().filter(|e| mounts(e.id).is_some()) {
        let p = Profile::installed(e.id).unwrap();
        let start = std::time::Instant::now();
        assert!(p.verify());
        eprintln!("{} digest {} ms", e.label, start.elapsed().as_millis());
    }
}
