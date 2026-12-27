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
#[test]
fn private_snapshot_rejects_a_modified_program() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Profile::installed(ChatEngine::Claude).unwrap();
    p.binary = dir.path().join("source");
    fs::write(&p.binary, b"good").unwrap();
    p.digest = format!("{:x}", Sha256::digest(b"good"));
    let copy = private_binary(&p, dir.path()).unwrap();
    fs::write(&p.binary, b"changed").unwrap();
    assert!(Profile::matches(&copy, &p.digest));
    assert!(private_binary(&p, tempfile::tempdir().unwrap().path()).is_err());
}
#[test]
fn confined_acp_args_and_permission_rules() {
    let script = r#"
import sys, pathlib, json
root=work=provider=pathlib.Path('/fixture')
ENGINE='kilo'
PACKAGE=LOGIN=proxy=BINARY=''
sys.argv=['supervisor','acp']
exec(sys.stdin.read())
cmd,_ = command(True,False)
assert cmd[-2:]==['acp','--pure'] and '--proc' in cmd
config=json.loads(cmd[cmd.index('KILO_CONFIG_CONTENT')+1])
assert config==dict(permission={'*':'deny','tyller_*':'allow'},enabled_providers=['kilo'])
assert endpoints=={b'ai-gateway.kilo.ai:443'}
"#;
    use std::io::Write;
    let mut child = Command::new("/usr/bin/python3")
        .args(["-I", "-c", script])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(include_bytes!("../extra.py"))
        .unwrap();
    assert!(child.wait().unwrap().success());
}
