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
assert read()['method']=='model/list'
send(id=5,result=dict(data=[dict(model='listed',isDefault=True,hidden=False)]))
req=read()
assert 'model' not in req['params'] and req['params']['threadSource']=='user'
assert req['method']=='thread/start' and req['params']['ephemeral']
send(id=2,result=dict(thread=dict(id='thread'),model='listed',instructionSources=[],sandbox=dict(type='readOnly',networkAccess=False),approvalPolicy='never'))
for status in ('starting','ready'):
    send(method='mcpServer/startupStatus/updated',params=dict(threadId='thread',name='tyller',status=status,error=None))
inventory=read()
assert inventory['method']=='mcpServerStatus/list' and inventory['params']==dict(threadId='thread',detail='toolsAndAuthOnly')
send(id=6,result=dict(data=[dict(name='tyller',runtimeStatus='connected',tools=dict(task_list=dict(name='task_list')))]))
assert read()['params']['input'][0]['text']=='hello'
"#;
const TURN: &str =
    "send(method='account/updated',params={})\nsend(id=3,result=dict(turn=dict(id='turn')))\n";
const DONE: &str = "event('turn/completed',turn=dict(id='turn',status='completed'))\n";
fn fake(parts: &[&str]) -> Box<Session> {
    fake_model(parts, None)
}
fn fake_model(parts: &[&str], model: Option<String>) -> Box<Session> {
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.args(["-I", "-S", "-c", &format!("{START}{}", parts.concat())]);
    Box::new(
        Session::open(
            Transport::spawn(cmd).unwrap(),
            false,
            model,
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
        "engine_version_failed"
    );
    assert!(Transport::spawn(Command::new("/nonexistent/tyller-test")).is_err());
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
            "engine_version_failed"
        );
    }
    assert_eq!(
        error(&["send(method='remoteControl/status/changed',params=dict(status='connected'))"]),
        "engine_operation_denied"
    );
}

#[test]
fn only_scoped_bridge_events_and_missing_host_fails_closed() {
    let notice = format!(
        "send(method='warning',params=dict(message='{}'))\n",
        super::protocol::CODE_MODE_DISABLED
    );
    let event = |server: &str, tool: &str| {
        format!("event('item/started',turnId='turn',item=dict(type='mcpToolCall',server='{server}',tool='{tool}'))\n")
    };
    assert_eq!(error(&[THREAD, TURN, &notice]), "engine_code_host_failed");
    let mut s = fake(&[THREAD, TURN, &event("tyller", "task_list"), DONE]);
    assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Started { .. })));
    assert!(matches!(
        s.next(WAIT).unwrap(),
        Some(Event::Tool("task_list"))
    ));
    assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Step { .. })));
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
        THREAD.replace("runtimeStatus='connected'", "runtimeStatus='failed'"),
        THREAD.replace(
            "task_list=dict(name='task_list')",
            "shell=dict(name='shell')",
        ),
        THREAD.replace(
            "task_list=dict(name='task_list')",
            "task_list=dict(name='wrong')",
        ),
        THREAD.replace("name='tyller'", "name='codex_apps'"),
        THREAD.replace("instructionSources=[]", "instructionSources=['local']"),
        THREAD.replace("('starting','ready')", "('starting','failed')"),
    ] {
        assert_eq!(error(&[&altered]), "engine_operation_denied");
    }
}

#[test]
fn rejects_missing_model_metadata() {
    assert_eq!(error(&[THREAD, TURN, "send(method='warning',params=dict(threadId='thread',message='Model metadata for default not found.'))"]), "model_unavailable");
}

#[test]
fn only_listed_overrides_and_the_reported_default_are_usable() {
    for fixture in [
        THREAD.replace("hidden=False", "hidden=True"),
        THREAD.replace("isDefault=True", "isDefault=False"),
        THREAD.replace(
            "model='listed',instructionSources",
            "model='wrong',instructionSources",
        ),
    ] {
        assert_eq!(error(&[&fixture]), "model_unavailable");
    }
    let mut missing = fake_model(&[THREAD], Some("unlisted".into()));
    assert_eq!(
        missing.next(WAIT).err().as_deref(),
        Some("model_unavailable")
    );
    let fixture = THREAD.replace("isDefault=True", "isDefault=False").replace(
        "'model' not in req['params']",
        "req['params']['model']=='listed'",
    );
    let mut ok = fake_model(&[&fixture, TURN, DONE], Some("listed".into()));
    assert!(matches!(ok.next(WAIT), Ok(Some(Event::Started { .. }))));
}

#[test]
fn chat_only_rejects_a_connected_bridge_before_sending_input() {
    let thread = THREAD.split("for status").next().unwrap();
    let mut cmd = Command::new("/usr/bin/python3");
    let script=format!("{START}{thread}\nassert read()['method']=='mcpServerStatus/list'\nsend(id=6,result=dict(data=[dict(name='tyller',runtimeStatus='connected',tools=dict(task_list=dict(name='task_list')))]))");
    cmd.args(["-I", "-S", "-c", &script]);
    let mut session = Session::open(
        Transport::spawn(cmd).unwrap(),
        true,
        None,
        String::new(),
        "hello".into(),
    )
    .unwrap();
    assert!(matches!(session.next(WAIT),Err(e) if e=="engine_operation_denied"));
}

#[test]
fn commentary_is_not_a_final_answer() {
    for final_reply in [false, true] {
        let mut s = fake(&[
            THREAD,
            TURN,
            r#"
event('item/started',turnId='turn',item=dict(type='reasoning'))
event('item/completed',turnId='turn',item=dict(id='a',type='agentMessage',phase='commentary',text='Checking'))
"#,
            if final_reply {
                "event('item/completed',turnId='turn',item=dict(id='b',type='agentMessage',phase='final_answer',text='Result'))\n"
            } else {
                ""
            },
            DONE,
        ]);
        assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Started { .. })));
        assert!(matches!(
            s.next(WAIT).unwrap(),
            Some(Event::Activity("thinking"))
        ));
        assert!(
            matches!(s.next(WAIT).unwrap(), Some(Event::FinalText{ text,.. }) if text=="Checking")
        );
        assert!(matches!(
            s.next(WAIT).unwrap(),
            Some(Event::Phase { answer: false, .. })
        ));
        if final_reply {
            assert!(
                matches!(s.next(WAIT).unwrap(), Some(Event::FinalText{ text,.. }) if text=="Result")
            );
            assert!(matches!(
                s.next(WAIT).unwrap(),
                Some(Event::Phase { answer: true, .. })
            ));
            assert!(matches!(
                s.next(WAIT).unwrap(),
                Some(Event::Ended(Outcome::Completed))
            ));
        } else {
            assert!(
                matches!(s.next(WAIT).unwrap(), Some(Event::Ended(Outcome::Failed(reason))) if reason=="incomplete_reply")
            );
        }
    }
}

#[test]
fn image_requires_model_permission_and_uses_inline_url() {
    for modality in ["image", "text"] {
        let mut cmd = Command::new("/usr/bin/python3");
        let script=THREAD.replace("hidden=False",&format!("hidden=False,inputModalities=['{modality}']")).replace("assert read()['params']['input'][0]['text']=='hello'","blocks=read()['params']['input']\nassert blocks[0]['text']=='hello' and blocks[1]==dict(type='image',url='data:image/png;base64,YWJj')");
        cmd.args(["-I", "-S", "-c", &format!("{START}{script}{TURN}{DONE}")]);
        let mut s = Session::open(
            Transport::spawn(cmd).unwrap(),
            false,
            None,
            String::new(),
            super::super::engine::Prompt::fixture("hello"),
        )
        .unwrap();
        let result = s.next(WAIT);
        if modality == "image" {
            assert!(matches!(result, Ok(Some(Event::Started { .. }))));
        } else {
            assert!(matches!(result,Err(e) if e=="images_unsupported"));
        }
    }
}

#[test]
fn only_image_turns_can_write_and_receive_a_large_echo() {
    let echo = |allowance| {
        let mut cmd = Command::new("/usr/bin/python3");
        cmd.args(["-I", "-S", "-c", "import sys;print(input(),flush=True)"]);
        let mut t = Transport::spawn(cmd).unwrap();
        t.image_bytes = allowance;
        t
    };
    let payload = serde_json::json!({"data":"A".repeat(600*1024)});
    assert!(echo(0).send(payload.clone()).is_err());
    let mut t = echo(600 * 1024);
    t.send(payload.clone()).unwrap();
    let start = Instant::now();
    loop {
        if let Some(frame) = t.frame().unwrap() {
            assert!(frame == payload);
            break;
        }
        assert!(start.elapsed() < WAIT);
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn effort_is_checked_against_the_turn_catalog() {
    for level in ["high", "invalid"] {
        let mut cmd = Command::new("/usr/bin/python3");
        let script = THREAD
            .replace(
                "hidden=False",
                "hidden=False,supportedReasoningEfforts=[dict(reasoningEffort='high')]",
            )
            .replace(
                "assert read()['params']['input'][0]['text']=='hello'",
                "assert read()['params']['effort']=='high'",
            );
        cmd.args(["-I", "-S", "-c", &format!("{START}{script}{TURN}{DONE}")]);
        let mut prompt = super::super::engine::Prompt::from("hello");
        prompt.effort = Some(level.into());
        let mut session = Session::open(
            Transport::spawn(cmd).unwrap(),
            false,
            None,
            String::new(),
            prompt,
        )
        .unwrap();
        let result = session.next(WAIT);
        if level == "high" {
            assert!(matches!(result, Ok(Some(Event::Started { .. }))))
        } else {
            assert!(matches!(result,Err(e) if e=="effort_refused"))
        }
    }
}

#[test]
fn usage_is_correlated_and_never_enqueued_as_activity() {
    let mut s = fake(&[
        THREAD,
        TURN,
        r#"
event('turn/started',turn=dict(id='turn'))
for turn,n in [('turn',3),('turn',11),('turn',11),('other',500)]:
    event('thread/tokenUsage/updated',turnId=turn,tokenUsage=dict(total=dict(outputTokens=n),last=dict(outputTokens=8)))
"#,
        DONE,
    ]);
    assert!(matches!(s.next(WAIT), Ok(Some(Event::Started { .. }))));
    assert!(matches!(s.next(WAIT), Ok(Some(Event::Ended(_)))));
    assert_eq!(s.stats().unwrap().output, 11);
}

#[test]
fn passive_compaction_does_not_block_the_answer_or_authorize_tools() {
    let notice = r#"
event('item/started',turnId='turn',item=dict(type='contextCompaction',id='c'))
event('thread/compacted',turnId='turn')
event('item/completed',turnId='turn',item=dict(type='contextCompaction',id='c'))
"#;
    let mut s = fake(&[
        THREAD,
        TURN,
        notice,
        r#"
event('item/completed',turnId='turn',item=dict(type='agentMessage',id='a',text='ok'))
event('turn/completed',turn=dict(id='turn',status='completed',items=[dict(type='contextCompaction',id='c')]))
"#,
    ]);
    assert!(matches!(s.next(WAIT), Ok(Some(Event::Started { .. }))));
    assert!(matches!(s.next(WAIT), Ok(Some(Event::FinalText { .. }))));
    assert!(matches!(
        s.next(WAIT),
        Ok(Some(Event::Ended(Outcome::Completed)))
    ));
    assert_eq!(s.turn_context().unwrap().compactions.len(), 1);
    assert_eq!(
        error(&[
            THREAD,
            TURN,
            notice,
            "event('item/started',turnId='turn',item=dict(type='unknownTool'))\n"
        ]),
        "engine_operation_denied"
    );
}

#[test]
fn a_working_turn_outlives_the_limit_and_a_silent_one_ends() {
    let work = "for _ in range(12):\n    time.sleep(.1)\n    event('item/reasoning/textDelta',turnId='turn')\n";
    let mut s = fake(&[THREAD, TURN, work, DONE]);
    assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Started { .. })));
    let start = Instant::now();
    loop {
        // Shorten the limit to less than the whole turn.
        s.deadline = s.deadline.min(Instant::now() + Duration::from_millis(900));
        if let Some(Event::Ended(outcome)) = s.next(Duration::from_millis(40)).unwrap() {
            assert!(matches!(outcome, Outcome::Completed));
            break;
        }
    }
    assert!(start.elapsed() > Duration::from_millis(900));
    assert!(!s.silent());

    let mut s = fake(&[THREAD, TURN, "time.sleep(30)"]);
    assert!(matches!(s.next(WAIT).unwrap(), Some(Event::Started { .. })));
    assert!(!s.silent());
    s.deadline = Instant::now();
    assert!(s.next(Duration::from_millis(40)).is_err());
    assert_eq!(s.cause(), Some("engine_silent"));
}
