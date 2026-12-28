use super::*;
use std::process::Stdio;

const WAIT: Duration = Duration::from_secs(3);
const FIXTURE: &str = r#"
import json,os,sys
assert sys.argv[2:]==['acp']
assert set(os.environ)<=set(['LC_CTYPE'])
mode=sys.argv[1]
def read(method):
    v=json.loads(input())
    assert v['method']==method and v['jsonrpc']=='2.0'
    return v['params']
def reply(i,**result):
    print(json.dumps(dict(jsonrpc='2.0',id=i,result=result)),flush=True)
def update(kind):
    data=dict(sessionUpdate=kind,content=dict(type='text',text='ok'))
    print(json.dumps(dict(jsonrpc='2.0',method='session/update',
        params=dict(sessionId='fixture',update=data))),flush=True)
assert read('initialize')==dict(protocolVersion=1,clientCapabilities={})
reply(1,protocolVersion=1)
params=read('session/new')
assert params['cwd']==os.getcwd()
if mode=='bridge':
    assert params['mcpServers']==[dict(name='tyller',command='/bin/tyller-bridge',args=[],env=[])]
    os.write(4,b'agent_spawn')
    assert os.read(3,11)==b'agent_spawn'
else:
    assert params['mcpServers']==[]
model='opencode/example'
options=[dict(id='model',currentValue=model,options=[dict(value=x) for x in
    [model,model,'other/model','opencode/../file','opencode/--flag','opencode/']])]
reply(2,sessionId='fixture',configOptions=options)
if mode=='catalog': sys.exit()
assert read('session/set_config_option')==dict(sessionId='fixture',configId='model',value=model)
reply(3,configOptions=options)
assert read('session/prompt')==dict(sessionId='fixture',prompt=[dict(type='text',text='hello')])
if mode=='cancel':
    assert read('session/cancel')==dict(sessionId='fixture')
    reply(4,stopReason='cancelled')
elif mode=='error':
    print(json.dumps(dict(jsonrpc='2.0',id=4,error=dict(code=-32000,message='private'))))
elif mode=='denied':
    print(json.dumps(dict(jsonrpc='2.0',id=9,method='fs/read_text_file')))
else:
    if mode=='bridge': update('tool_call')
    update('agent_thought_chunk')
    update('agent_message_chunk')
    reply(4,stopReason='end_turn')
"#;

fn command(dir: &tempfile::TempDir, mode: &str) -> Command {
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.current_dir(dir.path())
        .args(["-I", "-c", FIXTURE, mode]);
    cmd
}

fn session(mode: &str) -> Session {
    for_engine(ENGINE, mode, "opencode/example")
}
fn for_engine(engine: ChatEngine, mode: &str, model: &str) -> Session {
    let dir = tempfile::tempdir().unwrap();
    let bridge = (mode == "bridge").then(|| {
        Bridge(
            Command::new("/bin/cat")
                .env_clear()
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    });
    let mut cmd = Command::new("/usr/bin/python3");
    cmd.current_dir(dir.path()).args([
        "-I",
        "-c",
        &FIXTURE.replace("opencode/example", model),
        mode,
    ]);
    let mut s = Session::open(
        engine,
        cmd,
        bridge,
        Some(dir),
        Some(model.into()),
        Some("hello".into()),
    )
    .unwrap();
    assert!(matches!(s.next(WAIT), Ok(Some(Event::Started { .. }))));
    s
}

#[test]
fn catalog_never_prompts_and_only_offers_public_models() {
    let dir = tempfile::tempdir().unwrap();
    let rows = discover(command(&dir, "catalog")).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "opencode/example");
    assert!(!registry::models::valid(ChatEngine::Claude, &rows[0].id));
    assert!(!registry::models::valid(ChatEngine::Codex, &rows[0].id));
    let entry = ENGINE.entry().unwrap();
    assert!(entry.stream && entry.tools && !entry.resume);
    assert_eq!(entry.destination, "opencode");
    assert!(
        !serde_json::from_str::<ChatEngine>(r#""freebuff""#)
            .unwrap()
            .entry()
            .unwrap()
            .stream
    );
}

#[test]
fn private_bridge_and_chat_only_stream_the_same_text() {
    for mode in ["bridge", "chat"] {
        let mut s = session(mode);
        if mode == "bridge" {
            assert!(matches!(s.next(WAIT), Ok(Some(Event::Activity("tool")))));
        }
        assert!(matches!(
            s.next(WAIT),
            Ok(Some(Event::Activity("thinking")))
        ));
        assert!(matches!(s.next(WAIT),Ok(Some(Event::Delta{text,..})) if text=="ok"));
        assert!(matches!(
            s.next(WAIT),
            Ok(Some(Event::Ended(Outcome::Completed)))
        ));
        Box::new(s).end(WAIT).unwrap();
    }
}

#[test]
fn stop_cancels_once_then_reaps_the_turn() {
    let mut s = session("cancel");
    let root = s.cwd.clone();
    s.cancel().unwrap();
    Box::new(s).end(WAIT).unwrap();
    assert!(!std::path::Path::new(&root).exists());
}

#[test]
fn rejects_client_operations_and_redacts_errors() {
    terminal_error(session("error"));
    assert!(matches!(session("denied").next(WAIT),Err(e) if e==DENIED));
    assert!(update(&json!({"sessionUpdate":"tool_call"}), false, &mut 0).is_err());
    let mut s = session("chat");
    assert!(s
        .handle(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"wrong"}}))
        .is_err());
}

#[test]
fn additional_engines_require_model_confirmation_and_refuse_client_tools() {
    for (engine, model) in [
        (ChatEngine::Kilo, "kilo/kilo-auto/free"),
        (ChatEngine::Antigravity, "gemini-model"),
        (ChatEngine::CommandCode, "deepseek/deepseek-v4.1-flash"),
        (ChatEngine::CommandCode, "recursive/flint-v1.1:free"),
    ] {
        let mut s = for_engine(engine, "bridge", model);
        assert!(matches!(s.next(WAIT), Ok(Some(Event::Activity("tool")))));
        assert!(matches!(
            s.next(WAIT),
            Ok(Some(Event::Activity("thinking")))
        ));
        assert!(matches!(s.next(WAIT),Ok(Some(Event::Delta{text,..})) if text=="ok"));
        assert!(matches!(
            s.next(WAIT),
            Ok(Some(Event::Ended(Outcome::Completed)))
        ));
        Box::new(s).end(WAIT).unwrap();
        let mut s = for_engine(engine, "cancel", model);
        for method in [
            "session/request_permission",
            "terminal/create",
            "fs/write_text_file",
            "web/fetch",
        ] {
            let request = json!({"jsonrpc":"2.0","id":42,"method":method});
            assert!(matches!(s.handle(request), Err(e) if e == DENIED));
        }
        s.cancel().unwrap();
        Box::new(s).end(WAIT).unwrap();
        terminal_error(for_engine(engine, "error", model));
        assert!(matches!(for_engine(engine,"denied",model).next(WAIT),Err(e) if e==DENIED));
    }
    for model in ["kilo/../foo", "kilo/--bad", "kilo/", "openai/foo"] {
        assert!(!registry::models::valid(ChatEngine::Kilo, model));
    }
}

#[test]
fn kilo_ignores_paid_models_and_finds_late_anonymous_route() {
    let mut options = vec![json!({"value":"kilo/paid/model"}); 120];
    let engine = ChatEngine::Kilo;
    assert!(catalog(engine, &json!({"options":options})).is_err());
    options.push(json!({"value":"kilo/kilo-auto/free"}));
    let models = catalog(engine, &json!({"options":options})).unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "kilo/kilo-auto/free");
}

fn terminal_error(mut s: Session) {
    assert!(matches!(
        s.next(WAIT),
        Ok(Some(Event::Ended(Outcome::Failed(reason)))) if reason == "login_required"
    ));
    assert!(s.phase == Phase::Done);
    Box::new(s).end(WAIT).unwrap();
}

#[test]
fn commandcode_catalog_preserves_free_model_ids() {
    let ids = [
        "recursive/flint-v1.1:free",
        "reflection/beam-contributor:free",
        "stealth/glyph-cluster:free",
        "stealth/crux-alpha:free",
    ];
    let options = ids.map(|id| json!({"value":id}));
    let rows = catalog(ChatEngine::CommandCode, &json!({"options": options})).unwrap();
    assert_eq!(rows.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ids);
    for engine in [
        ENGINE,
        ChatEngine::Claude,
        ChatEngine::Codex,
        ChatEngine::Kilo,
        ChatEngine::Antigravity,
    ] {
        assert!(!registry::models::valid(engine, "example:free"));
        assert!(!registry::models::valid(engine, "opencode/example:free"));
    }
    assert!(!registry::models::valid(
        ChatEngine::CommandCode,
        &format!("{}:free", "x".repeat(60))
    ));
}

#[test]
fn commandcode_qualified_model_ids_are_two_safe_names() {
    let engine = ChatEngine::CommandCode;
    for id in ["deepseek/deepseek-v4.1-flash", "gpt-5.4-mini"] {
        assert!(registry::models::valid(engine, id));
    }
    for id in [
        "a/b:paid",
        "a/b:free:free",
        "a:free/b",
        "a/:free",
        "a/b:FREE",
        ":free",
        "provider/../name",
        "/name",
        "a/b/c",
        "--flag/name",
        "a/-x",
        "a/",
    ] {
        assert!(!registry::models::valid(engine, id));
    }
}

#[test]
fn acp_rate_limits_are_actionable_without_provider_details() {
    for engine in [
        ENGINE,
        ChatEngine::Kilo,
        ChatEngine::Antigravity,
        ChatEngine::CommandCode,
    ] {
        let failure = engine.entry().unwrap().failure;
        for error in [
            json!({"code":401}),
            json!({"status":"401"}),
            json!({"code":-32603,"data":{"statusCode":401}}),
        ] {
            assert_eq!(failure(&error), "login_required");
        }
        assert_eq!(
            failure(&json!({"message":"request 401 failed"})),
            "engine_failed"
        );
        for error in [
            json!({"code":429}),
            json!({"code":-32603,"message":"Provider Error: 429 Too Many Requests"}),
            json!({"code":-32603,"data":{"statusCode":"429"}}),
        ] {
            assert_eq!(failure(&error), "quota_exhausted");
        }
        assert_eq!(
            failure(&json!({"message":"request 1429 failed"})),
            "engine_failed"
        );
        assert_eq!(
            failure(
                &json!({"code":-32603,"message":"403: This model is not available on your current plan."})
            ),
            "model_unavailable"
        );
        assert_eq!(
            failure(&json!({"code":403,"message":"Forbidden"})),
            "engine_failed"
        );
    }
}

#[test]
fn only_tool_calls_split_streamed_paragraphs() {
    let mut paragraph = 0;
    let chunk =
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"part"}});
    let item = |n: &mut u64| match update(&chunk, true, n).unwrap() {
        Some(Event::Delta { item, .. }) => item,
        _ => panic!("missing text"),
    };
    let first = item(&mut paragraph);
    assert_eq!(first, item(&mut paragraph));
    update(&json!({"sessionUpdate":"tool_call"}), true, &mut paragraph).unwrap();
    let second = item(&mut paragraph);
    assert_ne!(first, second);
    update(
        &json!({"sessionUpdate":"tool_call_update"}),
        true,
        &mut paragraph,
    )
    .unwrap();
    assert_eq!(second, item(&mut paragraph));
}
