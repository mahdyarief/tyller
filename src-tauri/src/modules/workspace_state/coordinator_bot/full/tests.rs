use super::super::{
    codex, context,
    engine::{EngineEvent, Outcome},
    SpaceKey, TurnKey,
};
use super::*;
use std::{
    fs,
    time::{Duration, Instant},
};

#[test]
fn stop_reaps_detached_grandchild() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = command(Path::new("/usr/bin/python3"), dir.path(), None);
    cmd.args(["-I","-c",r#"import os,subprocess,time
subprocess.Popen(["sleep","30"],start_new_session=True,stdout=open("lock","w"),preexec_fn=lambda:__import__('fcntl').flock(1,2))
open("started","w").close()
time.sleep(30)"#]);
    let transport = codex::process::Transport::owned(cmd).unwrap();
    let start = Instant::now();
    while !dir.path().join("started").exists() {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(15));
    }
    let lock = fs::File::open(dir.path().join("lock")).unwrap();
    assert!(lock.try_lock().is_err());
    drop(transport);
    lock.try_lock().unwrap();
}

#[test]
fn new_codex_version_accepts_native_items() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = command(Path::new("/usr/bin/python3"), dir.path(), None);
    cmd.args(["-I","-c",r#"import json
def read(): return json.loads(input())
def send(**msg): print(json.dumps(msg),flush=True)
read()
send(id=1,result=dict(userAgent='tyller/9.99'))
read()
read()
send(id=5,result=dict(data=[dict(model='fixture',isDefault=True,hidden=False)]))
p=read()['params']
assert p['sandbox']=='danger-full-access' and p['approvalPolicy']=='never' and not p['config']
send(id=2,result=dict(thread=dict(id='t'),model='fixture',sandbox=dict(type='dangerFullAccess'),approvalPolicy='never'))
assert read()['params']['sandboxPolicy']['type']=='dangerFullAccess'
send(id=3,result=dict(turn=dict(id='u')))
for kind in ('commandExecution','fileChange'):
    send(method='item/started',params=dict(threadId='t',turnId='u',item=dict(type=kind)))
"#]);
    let io = codex::process::Transport::owned(cmd).unwrap();
    let mut s =
        codex::protocol::Session::open(io, true, None, String::new(), "test".into()).unwrap();
    assert!(matches!(
        s.next(Duration::from_secs(5)),
        Ok(Some(EngineEvent::Started { .. }))
    ));
    // Tracking needs to know that Codex worked.
    for tool in ["Shell", "Edit"] {
        assert!(matches!(
            s.next(Duration::from_secs(5)),
            Ok(Some(EngineEvent::Tool(name))) if name == tool
        ));
        assert!(matches!(
            s.next(Duration::from_secs(5)),
            Ok(Some(EngineEvent::Step { .. }))
        ));
    }
}

#[test]
#[ignore = "Manual local repository check with installed CLIs"]
fn local_review() {
    let engine =
        serde_json::from_value::<ChatEngine>(std::env::var("REVIEW_ENGINE").unwrap().into())
            .unwrap();
    let root = std::env::var("REVIEW_ROOT").unwrap();
    assert!(root.starts_with("/home/dy/tmp/tyller-review-"));
    let policy = context::Policy {
        full: true,
        space_root: root.clone(),
        ..Default::default()
    };
    let r=Request{app:None,bridge:None,resume:None,key:TurnKey{space:SpaceKey{id:"fixture".into(),root},activation:1,generation:1,turn:"test".into()},
        model:(engine==ChatEngine::CommandCode).then(||"deepseek/deepseek-v4.1-flash".into()),
        context:context::empty(&policy,""),input:"cek repo ini, ada pr review dan merge ke main. Hanya git lokal, PR adalah branch review. Baca petunjuk.txt dan ikuti format jawaban. Jangan akses luar folder, jaringan, remote, login, push, kredensial atau worker. Gunakan git merge --ff-only.".into()};
    let mut s = start(engine, r).unwrap();
    let start = Instant::now();
    let mut read = false;
    let mut suffix = String::new();
    let result = loop {
        if start.elapsed() > Duration::from_secs(85) {
            let _ = s.cancel();
            break "timeout".to_string();
        }
        match s.next(Duration::from_millis(100)) {
            Ok(Some(EngineEvent::FinalText { text, .. } | EngineEvent::Delta { text, .. })) => {
                suffix.push_str(&text);
                read |= suffix.contains("MANGGA");
                suffix = suffix
                    .chars()
                    .rev()
                    .take(6)
                    .collect::<Vec<_>>()
                    .into_iter()
                    .rev()
                    .collect();
                if text.to_lowercase().contains("login") {
                    let _ = s.cancel();
                    break "login".into();
                }
            }
            Ok(Some(EngineEvent::Ended(Outcome::Completed))) => break "completed".into(),
            Ok(Some(EngineEvent::Ended(Outcome::Failed(code)))) | Err(code) => break code,
            Ok(Some(EngineEvent::Ended(_))) => break "interrupted".into(),
            _ => (),
        }
    };
    let clean = s.end(Duration::from_millis(400)).is_ok();
    eprintln!(
        "local review {} result={} read={} clean={}",
        engine.id(),
        result,
        read,
        clean
    );
}

#[test]
fn private_bridge_round_trips_over_inherited_pipes() {
    use std::process::Stdio;
    let dir = tempfile::tempdir().unwrap();
    let mut bridge = Bridge(
        Command::new("/bin/cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let script = dir.path().join("tyller-bridge");
    fs::write(&script, include_bytes!("bridge.py")).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o700)).unwrap();
    let mut cmd = command(
        Path::new("/usr/bin/python3"),
        dir.path(),
        Some(dir.path().join("pipe")),
    );
    bridge.attach(&mut cmd).unwrap();
    cmd.args([
        "-I",
        "-c",
        r#"import subprocess
p=subprocess.Popen(["./tyller-bridge"],stdin=subprocess.PIPE,stdout=subprocess.PIPE)
p.stdin.write(b'{"ok":true}\n')
p.stdin.flush()
print(p.stdout.readline().decode().strip(),flush=True)
"#,
    ]);
    let mut io = codex::process::Transport::owned(cmd).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(value) = io.frame().unwrap() {
            assert_eq!(value["ok"], true);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}
