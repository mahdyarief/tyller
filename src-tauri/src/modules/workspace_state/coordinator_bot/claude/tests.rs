use super::super::{
    codex::launcher::Bridge,
    engine::{EngineEvent as Event, Outcome},
};
use super::{process, protocol::Protocol, Stream};
use serde_json::json;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
    sync::LazyLock,
    time::{Duration, Instant},
};

/// What the system itself adds to an empty environment, as JSON. Apple's `/usr/bin/python3`
/// is a shim that exports SDK paths. Its first start takes seconds, so read this before a
/// timed step: the limits then measure the session and not the shim.
pub(super) static CLEAN_ENV: LazyLock<String> = LazyLock::new(|| {
    let output = Command::new("/usr/bin/python3")
        .env_clear()
        .args([
            "-I",
            "-c",
            "import json,os;print(json.dumps(dict(os.environ)))",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
});

const FAKE: &str = r#"#!/usr/bin/python3 -I
import json,sys,os,time
args=sys.argv[1:]
def option(key):return args[args.index(key)+1]
assert option('--tools')=='' and option('--setting-sources')==''
assert option('--permission-mode')=='dontAsk' and option('--permission-prompts')=='none'
assert '--strict-mcp-config' in args and '--disable-slash-commands' in args and '--no-session-persistence' in args
assert list(json.loads(option('--mcp-config'))['mcpServers'])==['tyller']
settings=json.loads(option('--settings'))
assert settings['disableAllHooks'] and not settings['autoMemoryEnabled']
assert len(settings['enabledPlugins'])==7 and not any(settings['enabledPlugins'].values())
assert option('--model')=='local-model'
assert os.environ.items()<= CLEAN_ENV.items()
assert 'private text' not in str(args)
os.write(4,b'ping\n')
assert os.read(3,10)==b'ping\n'
p=json.loads(input())
assert option('--input-format')=='stream-json' and p['type']=='user' and p['message']['role']=='user'
text,*images=p['message']['content']
assert text['type']=='text' and 'YWJj' not in str(args)
assert option('--append-system-prompt-file')=='/etc/tyller/rules.txt'
p=dict(user=text['text'],context=open('rules/rules.txt').read())
if p['user']=='image':
 assert images==[dict(type='image',source=dict(type='base64',media_type='image/png',data='YWJj'))]
else: assert not images
if p['user']=='effort':assert option('--effort')=='high'
else:assert '--effort' not in args
assert p['context']=='private text'
assert ('--continue' in args)==(p['user']=='resume')
def send(kind,**v):
 print(json.dumps(dict(type=kind,session_id='s',**v)),flush=True)
send('system',subtype='init',claude_code_version='2.1.358',permissionMode='dontAsk',mcp_servers=[dict(name='tyller',status='connected')],plugins=[],tools=['mcp__tyller__agent_list','mcp__tyller__task_list'])
send('stream_event',event=dict(type='content_block_delta',index=2,delta=dict(type='text_delta',text='part')))
if p['user']=='hold':time.sleep(30)
if p['user'].startswith('proposal'):
 send('assistant',message=dict(content=[dict(type='tool_use',name='mcp__tyller__agent_spawn')]))
 call=dict(jsonrpc='2.0',id=1,method='tools/call',params=dict(name='agent_spawn',arguments=dict(name='fixture')))
 os.write(4,(json.dumps(call)+'\n').encode())
 reply=json.loads(os.read(3,1024))
 assert reply['id']==1 and reply['result']['structuredContent']['status']=='pending'
 send('tool_progress',tool_name='mcp__tyller__agent_spawn')
 if p['user']=='proposal-delay':time.sleep(.3)
send('assistant',message=dict(id='a',model='m',usage=dict(input_tokens=21,output_tokens=3),content=[dict(type='text',text='complete'),dict(type='thinking',thinking='hidden')]))
if p['user']=='progress':send('tool_progress',tool_name='mcp__tyller__task_list')
mode=p['user']
def answer(stage):
 req=json.loads(input())
 assert req['type']=='control_request' and req['request']==dict(subtype='get_context_usage',detail='summary')
 if mode=='silent': return
 if mode=='broken':
  print('{"type":"control_response","response":',flush=True)
  return
 rows=[dict(name='private/path',tokens=1),dict(name='a'*65,tokens=1),dict(name='Bad',tokens=10**10)]
 rows+=[dict(name='Skills',tokens=23,id='secret',isDeferred=True)]*50
 body=dict(totalTokens=40 if stage==1 else 45,maxTokens=399999,categories=rows,account='secret')
 if mode=='large':body['tools']='x'*(1024*1024)
 if mode=='oversize':body['tools']='x'*(5*1024*1024)
 if mode=='final-error' and stage==2:
  send('control_response',response=dict(request_id=req['request_id'],subtype='error'))
  return
 if mode!='max':body['rawMaxTokens']=400000
 if mode=='invalid':body['totalTokens']=-1
 send('control_response',response=dict(request_id='wrong' if mode=='wrong' else req['request_id'],subtype='error' if mode=='error' else 'success',response=body))
live=mode in ('large','final-error','oversize')
if mode=='ordinary':send('assistant',message=dict(content=[],extra='x'*300000))
if live:
 answer(1)
 send('assistant',message=dict(id='a',model='m',usage=dict(input_tokens=21),content=[]))
 send('tool_progress',tool_name='mcp__tyller__task_list')
 send('assistant',message=dict(id='b',model='m',usage=dict(input_tokens=29,cache_read_input_tokens=2),content=[]))
 send('tool_progress',tool_name='mcp__tyller__task_list')
if mode in ('usage','max','silent','wrong','error','invalid','broken'):
 answer(1)
 send('tool_progress',tool_name='mcp__tyller__task_list')
 send('system',subtype='compact_boundary',uuid='boundary')
 send('assistant',message=dict(model='m',usage=dict(input_tokens=21),content=[]))
send('result',modelUsage=dict(m=dict(contextWindow=1000000)),usage=dict(output_tokens=0 if p['user']=='zero' else 8),subtype='success',is_error=False,result='file result' if p['user']=='progress' else 'complete')
if mode=='silent':time.sleep(30)
if live or mode in ('usage','max','wrong','error','invalid','broken'):
 answer(2)
 time.sleep(30)
"#;

fn fake(input: &str) -> Box<dyn Stream> {
    fixture(input, false)
}
fn fixture(input: &str, open: bool) -> Box<dyn Stream> {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("fake");
    let script = FAKE.replace("CLEAN_ENV", CLEAN_ENV.trim());
    let script = if open {
        script.replace("2.1.358", "99.0.0").replace(
            "option('--permission-prompts')=='none'",
            "'--permission-prompts' not in args and option('--provider')=='anthropic'",
        )
    } else {
        script
    };
    fs::write(&file, script).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o700)).unwrap();
    let mut server = if input.starts_with("proposal") {
        let mut server = Command::new("/usr/bin/python3");
        server.env_clear().args(["-I", "-c", r#"
import json
assert input() == 'ping'
print('ping',flush=True)
call=json.loads(input())
assert call['method']=='tools/call' and call['params']['name']=='agent_spawn'
content=dict(proposalId='fixture',status='pending')
print(json.dumps(dict(jsonrpc='2.0',id=call['id'],result=dict(structuredContent=content))),flush=True)
for line in __import__('sys').stdin: pass
"#]);
        server
    } else {
        Command::new("/bin/cat")
    };
    let bridge = Bridge(
        server
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut prompt = if input == "image" {
        super::super::engine::Prompt::fixture(input)
    } else {
        input.into()
    };
    if input == "effort" {
        prompt.effort = Some("high".into());
    }
    let stream = if open {
        process::launch_open(
            &file,
            tempfile::tempdir().unwrap(),
            Some(bridge),
            Some("local-model".into()),
            "private text".into(),
            prompt,
        )
    } else {
        process::launch(
            &file,
            tempfile::tempdir().unwrap(),
            Some(bridge),
            Some("local-model".into()),
            "private text".into(),
            prompt,
            (input == "resume").then(|| "s".into()),
        )
    }
    .unwrap();
    let mut stream = stream;
    assert!(matches!(
        stream.next(Duration::from_secs(3)),
        Ok(Some(Event::Started { .. }))
    ));
    stream
}
#[test]
fn both_stream_clis_receive_effort() {
    for open in [true, false] {
        let mut s = fixture("effort", open);
        assert!(matches!(
            s.next(Duration::from_secs(3)),
            Ok(Some(Event::Delta { .. }))
        ));
    }
}
#[test]
fn isolated_fake_reconciles_partial_and_final() {
    let mut stream = fake("finish");
    let next = |s: &mut dyn Stream| s.next(Duration::from_secs(1)).unwrap().unwrap();
    assert!(matches!(next(&mut *stream),Event::Delta{item,text} if item=="0-2" && text=="part"));
    assert!(
        matches!(next(&mut *stream),Event::FinalText{item,text} if item=="0-2" && text=="complete")
    );
    assert!(matches!(
        next(&mut *stream),
        Event::Ended(Outcome::Completed)
    ));
    stream.end(Duration::from_millis(400)).unwrap();
}
#[test]
fn stop_during_partial_reaps_silent_process() {
    let mut stream = fake("hold");
    assert!(matches!(
        stream.next(Duration::from_secs(1)),
        Ok(Some(Event::Delta { .. }))
    ));
    let start = Instant::now();
    stream.cancel().unwrap();
    stream.end(Duration::from_millis(400)).unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
}
#[test]
fn rejects_ambient_tools_approvals_and_wrong_session() {
    let mut p = Protocol::default();
    for frame in [
        json!({"type":"system","subtype":"init","claude_code_version":"2.1.358","session_id":"s","permissionMode":"dontAsk","plugins":[],"mcp_servers":[{"name":"tyller","status":"connected"}],"tools":["Bash"]}),
        json!({"type":"control_request"}),
        json!({"type":"result","session_id":"other","is_error":false,"subtype":"success"}),
    ] {
        assert!(p.frame(frame).is_err());
    }
    assert!(p.events.is_empty());
}
#[test]
fn quota_and_login_never_expose_diagnostics() {
    for (error, reason) in [
        ("authentication_failed", "login_required"),
        ("rate_limit", "quota_exhausted"),
    ] {
        let mut p = Protocol::default();
        assert_eq!(
            p.frame(json!({"type":"assistant","error":error,"message":{"content":"private"}}))
                .unwrap_err(),
            reason
        );
        assert!(p.events.is_empty());
    }
}

#[test]
fn verified_single_transcript_resumes_without_session_argv() {
    let stream = fake("resume");
    stream.end(Duration::from_millis(400)).unwrap();
}

#[test]
fn pinned_version_and_empty_ambient_configuration_are_required() {
    for (key, value) in [
        ("claude_code_version", json!("2.1.359")),
        ("plugins", json!(["builtin"])),
        ("skills", json!(["extra"])),
        ("memory_paths", json!(["CLAUDE.md"])),
        ("additional_directories", json!(["extra"])),
        ("tools", json!([])),
        ("permissionMode", json!("default")),
    ] {
        let mut init = json!({"type":"system","subtype":"init","session_id":"s","claude_code_version":"2.1.358","permissionMode":"dontAsk","plugins":[],"mcp_servers":[{"name":"tyller","status":"connected"}],"tools":["mcp__tyller__task_list"]});
        init[key] = value;
        assert!(Protocol::default().frame(init).is_err());
    }
}

#[test]
fn chat_only_rejects_even_tyller_tools() {
    let mut protocol = Protocol::new(None, true);
    let mut init = json!({"type":"system","subtype":"init","session_id":"s","claude_code_version":"2.1.358","permissionMode":"dontAsk","plugins":[],"mcp_servers":[],"tools":["mcp__tyller__task_list"]});
    assert!(protocol.frame(init.clone()).is_err());
    init["tools"] = json!([]);
    protocol.frame(init).unwrap();
    assert!(protocol.frame(json!({"type":"assistant","session_id":"s","message":{"content":[{"type":"tool_use","name":"mcp__tyller__task_list"}]}})).is_err());
}

#[test]
fn result_after_tool_progress_is_not_dropped() {
    let mut stream = fake("progress");
    let mut next = || stream.next(Duration::from_secs(1)).unwrap().unwrap();
    assert!(matches!(next(), Event::Delta { .. }));
    assert!(matches!(next(), Event::FinalText { .. }));
    assert!(matches!(next(), Event::Tool("task_list")));
    assert!(matches!(next(), Event::FinalText{text,..} if text=="file result"));
    assert!(matches!(next(), Event::Ended(Outcome::Completed)));
}

#[test]
fn openclaude_is_version_specific_and_denies_builtin_tools() {
    for input in ["hold", "finish"] {
        let mut stream = fixture(input, true);
        let timeout = Duration::from_secs(2);
        assert!(matches!(
            stream.next(timeout),
            Ok(Some(Event::Delta { .. }))
        ));
        if input == "hold" {
            stream.cancel().unwrap()
        } else {
            assert!(matches!(
                stream.next(timeout),
                Ok(Some(Event::FinalText { .. }))
            ));
            assert!(matches!(
                stream.next(timeout),
                Ok(Some(Event::Ended(Outcome::Completed)))
            ));
        }
        stream.end(timeout).unwrap();
    }
    let mut p = Protocol::new(None, false).openclaude(true);
    for name in ["Bash", "Edit", "WebSearch", "mcp__other__task_list"] {
        assert_eq!(p.frame(json!({"type":"system","subtype":"init","claude_code_version":"99.0.0","session_id":"fixture","permissionMode":"dontAsk","plugins":[],"mcp_servers":[{"name":"tyller","status":"connected"}],"tools":[name]})).unwrap_err(),"engine_operation_denied");
    }
    assert_eq!(
        p.frame(json!({"type":"assistant","error":"authentication_failed"}))
            .unwrap_err(),
        "login_required"
    );
}

#[test]
fn only_the_pinned_openclaude_descriptions_can_coexist_with_bridge_tools() {
    let mut init = json!({"type":"system","subtype":"init","session_id":"fixture","claude_code_version":"99.0.0","permissionMode":"dontAsk","plugins":[],"mcp_servers":[{"name":"tyller","status":"connected"}],"tools":["mcp__tyller__task_list"],
        "skills":["update-config","debug","simplify","pdf","batch","skill-doctor","less-permission-prompts","dataviz","auto-mode-setup","loop"]});
    let parse = |row| Protocol::default().openclaude(true).frame(row);
    parse(init.clone()).unwrap();
    for name in ["Skill", "Bash", "Write", "WebFetch"] {
        let mut bad = init.clone();
        bad["tools"][0] = json!(name);
        assert!(parse(bad).is_err());
    }
    init["skills"][2] = json!("local-skill");
    assert!(parse(init).is_err());
}

#[test]
fn openclaude_proposal_does_not_wait_for_approval_or_replace_result() {
    for input in ["proposal", "proposal-delay"] {
        let mut stream = fixture(input, true);
        let timeout = Duration::from_secs(2);
        assert!(matches!(
            stream.next(timeout),
            Ok(Some(Event::Delta { .. }))
        ));
        assert!(matches!(
            stream.next(timeout),
            Ok(Some(Event::Tool("agent_spawn")))
        ));
        assert!(matches!(stream.next(timeout), Ok(Some(Event::Step { .. }))));
        assert!(matches!(
            stream.next(timeout),
            Ok(Some(Event::Tool("agent_spawn")))
        ));
        let start = Instant::now();
        if input == "proposal-delay" {
            assert!(matches!(stream.next(Duration::from_millis(40)), Ok(None)));
        }
        assert!(matches!(
            stream.next(timeout),
            Ok(Some(Event::FinalText { .. }))
        ));
        assert!(matches!(
            stream.next(timeout),
            Ok(Some(Event::Ended(Outcome::Completed)))
        ));
        eprintln!("{input} to completed {:?}", start.elapsed());
        stream.end(timeout).unwrap();
    }
}

#[test]
fn both_peers_require_image_blocks_and_unchanged_permission_flags() {
    for open in [true, false] {
        let mut s = fixture("image", open);
        assert!(matches!(
            s.next(Duration::from_secs(2)),
            Ok(Some(Event::Delta { .. }))
        ));
        s.end(Duration::from_millis(400)).unwrap();
    }
}

#[test]
fn full_profile_ignores_startup_hooks_before_binding_the_session() {
    let mut p = super::protocol::Protocol::new(None, true);
    p.full = true;
    p.frame(serde_json::json!({"type":"system","subtype":"hook_started"}))
        .unwrap();
    assert!(p.events.is_empty());
    p.frame(serde_json::json!({"type":"system","subtype":"init","session_id":"fixture","tools":["Read","Shell"]}))
        .unwrap();
    assert!(p.events.pop_front().is_some());
    assert!(p
        .frame(serde_json::json!({"type":"result","session_id":"other"}))
        .is_err());
}

#[test]
fn both_stream_clis_prefer_nonzero_result_totals_to_message_snapshots() {
    for (open, input, expected) in [(false, "finish", 8), (true, "zero", 3)] {
        let mut s = fixture(input, open);
        while !matches!(
            s.next(Duration::from_secs(3)).unwrap().unwrap(),
            Event::Ended(_)
        ) {}
        assert_eq!(s.stats().unwrap().output, expected);
    }
}

#[test]
fn passive_boundaries_never_bind_a_session_or_admit_control_requests() {
    for open in [false, true] {
        for full in [false, true] {
            let mut p = Protocol::new(None, true).openclaude(open);
            p.full = full;
            p.frame(json!({"type":"system","subtype":"compact_boundary"}))
                .unwrap();
            assert!(p.events.is_empty());
            assert!(p
                .frame(json!({"type":"control_request","subtype":"compact_boundary"}))
                .is_err());
        }
    }
}

#[test]
fn only_bound_root_compaction_is_published() {
    for open in [false, true] {
        for full in [false, true] {
            let mut p = Protocol::new(None, true).openclaude(open);
            p.full = full;
            let version = if open { "99.0.0" } else { "2.1.358" };
            p.frame(json!({"type":"system","subtype":"init","session_id":"root","claude_code_version":version,"permissionMode":"dontAsk","plugins":[],"mcp_servers":[],"tools":[]})).unwrap();
            let mut frame = json!({"type":"system","subtype":"compact_boundary","session_id":"other","uuid":"key"});
            p.frame(frame.clone()).unwrap();
            frame["session_id"] = json!("root");
            frame["parent_tool_use_id"] = json!("child");
            p.frame(frame.clone()).unwrap();
            assert!(p.tracker.facts().is_none());
            frame["parent_tool_use_id"] = json!(null);
            p.frame(frame).unwrap();
            assert_eq!(p.tracker.facts().unwrap().compactions.len(), 1);
        }
    }
}

#[test]
fn context_control_is_bounded_optional_and_remeasured_after_compaction() {
    for mode in [
        "usage", "max", "silent", "wrong", "error", "invalid", "broken",
    ] {
        let mut stream = fixture(mode, mode == "max");
        let start = Instant::now();
        let mut early = false;
        loop {
            let event = stream.next(Duration::from_secs(1)).unwrap().unwrap();
            if matches!(event, Event::Ended(Outcome::Completed)) {
                break;
            }
            early |= stream
                .turn_context()
                .and_then(|c| c.window.as_ref())
                .is_some_and(|w| w.used == 40);
        }
        let facts = stream.turn_context().unwrap();
        let window = facts.window.as_ref().unwrap();
        assert_eq!(facts.compactions.len(), 1);
        if matches!(mode, "usage" | "max") {
            assert!(early);
            assert_eq!(
                (window.used, window.size),
                (45, if mode == "max" { 399999 } else { 400000 })
            );
            assert_eq!(window.categories.len(), 32);
            assert!(window
                .categories
                .iter()
                .all(|row| row.name == "Skills" && row.tokens == 23 && row.deferred));
            let stored = serde_json::to_string(facts).unwrap();
            assert!(!stored.contains("secret") && !stored.contains("account"));
        } else {
            assert_eq!((window.used, window.size), (21, 1000000));
            assert!(window.categories.is_empty());
        }
        stream.end(Duration::from_secs(1)).unwrap();
        assert!(start.elapsed() < Duration::from_secs(1));
    }
    let old = json!({"window":{"used":5,"size":10},"compactions":[]});
    let facts: super::super::TurnContext = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(facts).unwrap(), old);
}

#[test]
fn live_context_keeps_cli_size_and_refreshes_on_new_input() {
    for mode in ["large", "final-error", "oversize"] {
        let mut stream = fake(mode);
        let mut readings = Vec::new();
        loop {
            let event = stream.next(Duration::from_millis(50)).unwrap();
            let window = stream.turn_context().and_then(|c| c.window.as_ref());
            if mode != "oversize" {
                assert!(window.is_none_or(|w| w.size == 400000));
            }
            if matches!(event, Some(Event::Tool(_) | Event::Ended(_))) {
                readings.push(window.map(|w| (w.used, w.size, w.categories.len())));
            }
            if matches!(event, Some(Event::Ended(Outcome::Completed))) {
                break;
            }
        }
        let estimate = Some((31, 400000, 0));
        let early = Some((40, 400000, 32));
        match mode {
            "large" => assert_eq!(readings, [early, estimate, Some((45, 400000, 32))]),
            "final-error" => assert_eq!(readings, [early, estimate, estimate]),
            _ => assert_eq!(readings, [None, None, Some((31, 1000000, 0))]),
        }
    }
}

#[test]
fn oversized_assistant_frame_still_fails() {
    let mut stream = fake("ordinary");
    loop {
        match stream.next(Duration::from_secs(2)) {
            Ok(Some(Event::Delta { .. } | Event::FinalText { .. })) => (),
            Err(e) => {
                assert_eq!(e, "engine_transport");
                break;
            }
            _ => panic!("oversized assistant frame accepted"),
        }
    }
}
