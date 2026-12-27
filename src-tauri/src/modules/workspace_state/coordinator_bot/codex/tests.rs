use super::super::engine::{EngineEvent as Event, Outcome};
use super::{process::Transport, protocol::Session, Stream};
use std::{
    process::Command,
    time::{Duration, Instant},
};

const WAIT: Duration = Duration::from_secs(3);
const START: &str = r#"
import sys,json,time,os
def read():
    return json.loads(input())
def send(**v):
    print(json.dumps(v),flush=True)
def event(method,**p):
    send(method=method,params=dict(threadId='thread',**p))
assert sys.argv[1:]==['app-server','--stdio']
assert read()['method']=='initialize'
"#;
const THREAD: &str = r#"
sys.stderr.write('private'*20000)
sys.stderr.flush()
send(id=1,result=dict(userAgent='tyller/0.180.0 (Linux)'))
assert read()['method']=='initialized'
send(method='remoteControl/status/changed',params=dict(status='disabled'))
req=read()
assert req['params']['model']=='gpt-5.4'
assert req['method']=='thread/start' and req['params']['ephemeral']
send(id=2,result=dict(thread=dict(id='thread'),model='gpt-5.4',instructionSources=[],sandbox=dict(type='readOnly',networkAccess=False),approvalPolicy='never'))
for status in ('starting','ready'):
    send(method='mcpServer/startupStatus/updated',params=dict(threadId='thread',name='tyller',status=status,error=None))
assert read()['params']['input'][0]['text']=='hello'
"#;
const TURN: &str =
    "send(method='account/updated',params={})\nsend(id=3,result=dict(turn=dict(id='turn')))\n";
const DONE: &str = "event('turn/completed',turn=dict(id='turn',status='completed'))\n";
fn fake(parts: &[&str]) -> Box<Session> {
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.args(["-I", "-S", "-c", &format!("{START}{}", parts.concat())]);
    Box::new(
        Session::open(
            Transport::spawn(cmd).unwrap(),
            None,
            String::new(),
            "hello".into(),
        )
        .unwrap(),
    )
}
fn error(parts: &[&str]) -> String {
    let mut session = fake(parts);
    loop {
        match session.next(WAIT) {
            Err(e) => return e,
            Ok(Some(Event::Started { .. })) => (),
            _ => panic!("unexpected output"),
        }
    }
}
#[test]
fn split_early_multiple_and_duplicate_items() {
    let mut s = fake(&[
        THREAD,
        r#"
line=json.dumps(dict(method='item/agentMessage/delta',params=dict(threadId='thread',turnId='turn',itemId='a',delta='he')))
sys.stdout.write(line[:10])
sys.stdout.flush()
time.sleep(.02)
print(line[10:],flush=True)
"#,
        TURN,
        r#"
for key in ['a','a','b']:
    event('item/completed',turnId='turn',item=dict(id=key,type='agentMessage',text=key+'!'))
"#,
        DONE,
    ]);
    assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Started { .. })));
    assert!(matches!(s.next(WAIT).unwrap(),Some(Event::Delta{text,..}) if text=="he"));
    for expected in ["a!", "b!"] {
        assert!(matches!(s.next(WAIT).unwrap(),Some(Event::FinalText{text,..}) if text==expected));
    }
    assert!(matches!(
        s.next(WAIT).unwrap(),
        Some(Event::Ended(Outcome::Completed))
    ));
    s.end(WAIT).unwrap();
}
#[test]
fn malformed_oversized_and_eof_are_safe() {
    assert_eq!(error(&["print('private')"]), "invalid_frame");
    assert_eq!(error(&["print('x'*300000)"]), "frame_too_large");
    assert_eq!(error(&[THREAD, TURN]), "engine_transport");
    assert_eq!(
        error(&[
            THREAD,
            TURN,
            "event('turn/completed',turn=dict(id='old',status='completed'))"
        ]),
        "invalid_engine_response"
    );
}
#[test]
fn login_quota_and_version() {
    for (code, expected) in [(401, "login_required"), (429, "quota_exhausted")] {
        assert_eq!(
            error(&[&format!(
                "send(id=1,error=dict(code={code},message='private'))"
            )]),
            expected
        );
    }
    assert_eq!(
        error(&["send(id=1,result=dict(userAgent='old'))"]),
        "engine_unavailable"
    );
    assert!(Transport::spawn(Command::new("/nonexistent/tyller-test")).is_err());
    assert!(!super::Codex.available());
}
#[test]
fn denies_requests_and_ambient_tools() {
    assert_eq!(
        error(&["os.close(0)\nsend(id=9,method='item/commandExecution/requestApproval')"]),
        "engine_operation_denied"
    );
    for kind in [
        "commandExecution",
        "fileChange",
        "mcpToolCall",
        "webSearch",
        "dynamicToolCall",
    ] {
        assert_eq!(
            error(&[
                THREAD,
                TURN,
                &format!("event('item/started',turnId='turn',item=dict(type='{kind}'))")
            ]),
            "engine_operation_denied"
        );
    }
}
#[test]
fn stop_before_handshake_and_silent_group() {
    let mut s = fake(&["time.sleep(30)"]);
    s.cancel().unwrap();
    s.end(WAIT).unwrap();
    let mut s = fake(&[THREAD, TURN, "time.sleep(30)"]);
    assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Started { .. })));
    assert!(s.next(Duration::from_millis(20)).unwrap().is_none());
    let start = Instant::now();
    s.cancel().unwrap();
    assert!(s.end(Duration::from_millis(40)).is_err());
    assert!(start.elapsed() < Duration::from_secs(1));
}
#[test]
fn interrupt_requires_correlated_ack() {
    for status in ["interrupted", "completed"] {
        let mut s = fake(&[
            THREAD,
            TURN,
            "assert read()['method']=='turn/interrupt'\n",
            &format!("event('turn/completed',turn=dict(id='turn',status='{status}'))"),
        ]);
        s.next(WAIT).unwrap();
        s.cancel().unwrap();
        assert_eq!(s.end(WAIT).is_ok(), status == "interrupted");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn timeout_releases_descendant_file_lock_and_reaps_leader() {
    use std::os::fd::AsRawFd;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("group");
    let file = std::fs::File::create(&path).unwrap();
    let script = format!(
        r#"
import fcntl
f=open({:?},'w')
fcntl.flock(f,fcntl.LOCK_EX)
f.write(str(os.getpid()))
f.flush()
if os.fork()==0:
    time.sleep(10)
    sys.exit()
"#,
        path
    );
    let mut s = fake(&[THREAD, &script, TURN, "time.sleep(10)"]);
    assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Started { .. })));
    let pid = std::fs::read_to_string(path).unwrap();
    assert!(s.end(Duration::from_millis(20)).is_err());
    assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
    let start = Instant::now();
    while unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        assert!(start.elapsed() < Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn unverified_version_or_remote_control_is_denied() {
    for agent in [
        "tyller/0.180.1",
        "unknown tyller/0.180.0",
        "codex_cli_rs/0.180.0",
    ] {
        assert_eq!(
            error(&[&format!("send(id=1,result=dict(userAgent='{agent}'))")]),
            "engine_unavailable"
        );
    }
    assert_eq!(
        error(&["send(method='remoteControl/status/changed',params=dict(status='connected'))"]),
        "engine_operation_denied"
    );
}

#[test]
fn only_scoped_bridge_events_and_exact_disabled_warning() {
    let notice = format!(
        "send(method='warning',params=dict(message='{}'))\n",
        super::protocol::CODE_MODE_DISABLED
    );
    let event = |server: &str, tool: &str| {
        format!("event('item/started',turnId='turn',item=dict(type='mcpToolCall',server='{server}',tool='{tool}'))\n")
    };
    let mut s = fake(&[THREAD, TURN, &notice, &event("tyller", "task_list"), DONE]);
    assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Started { .. })));
    assert!(matches!(
        s.next(WAIT).unwrap(),
        Some(Event::Ended(Outcome::Completed))
    ));
    for (server, tool) in [
        ("ambient", "task_list"),
        ("tyller", "shell"),
        ("tyller", "approve"),
    ] {
        assert_eq!(
            error(&[THREAD, TURN, &event(server, tool)]),
            "engine_operation_denied"
        );
    }
}

#[test]
fn denies_alternate_mcp_before_sending_the_prompt() {
    for altered in [
        THREAD.replace("model='gpt-5.4'", "model='gpt-5.5'"),
        THREAD.replace("name='tyller'", "name='codex_apps'"),
        THREAD.replace("instructionSources=[]", "instructionSources=['local']"),
        THREAD.replace("('starting','ready')", "('starting','failed')"),
    ] {
        assert_eq!(error(&[&altered]), "engine_operation_denied");
    }
}

#[test]
fn rejects_missing_model_metadata() {
    assert_eq!(error(&[THREAD, TURN, "send(method='warning',params=dict(threadId='thread',message='Model metadata for default not found.'))"]), "engine_unavailable");
}
