use super::*;
use std::process::Stdio;

const ENGINE: ChatEngine = ChatEngine::OpenCode;
const KILO_DEFAULT: &str = "kilo/kilo-auto/free";

const WAIT: Duration = Duration::from_secs(3);
pub(super) const FIXTURE: &str = r#"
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
reply(1,protocolVersion=1,agentCapabilities=dict(promptCapabilities=dict(image=True)) if mode=='image' else {})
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
if mode=='default':
    options[0]['options'].insert(0,dict(value='kilo/openrouter/free'))
    options[0]['currentValue']='kilo/openrouter/free'
reply(2,sessionId='fixture',configOptions=options)
if mode=='catalog': sys.exit()
assert read('session/set_config_option')==dict(sessionId='fixture',configId='model',value=model)
options[0]['currentValue']=model
if mode in ('effort','probe','refuse'): options.append(dict(id='reasoning_effort',type='select',currentValue='low',options=[dict(value='low'),dict(value='high')]))
reply(3,configOptions=options)
if mode=='probe': sys.exit()
if mode in ('effort','refuse'):
    assert read('session/set_config_option')==dict(sessionId='fixture',configId='reasoning_effort',value='high')
    if mode=='effort': options[1]['currentValue']='high'
    reply(6,configOptions=options)
blocks=[dict(type='text',text='hello')]
if mode=='image': blocks.append(dict(type='image',mimeType='image/png',data='YWJj'))
assert read('session/prompt')==dict(sessionId='fixture',prompt=blocks)
if mode=='slow':
    import time
    for _ in range(12):
        time.sleep(.1)
        update('agent_thought_chunk')
    reply(4,stopReason='end_turn')
elif mode=='mute':
    input()
elif mode=='cancel':
    assert read('session/cancel')==dict(sessionId='fixture')
    reply(4,stopReason='cancelled')
elif mode in ('missing','overload','limited'):
    status={'missing':404,'overload':503,'limited':429}[mode]
    print(json.dumps(dict(jsonrpc='2.0',id=4,error=dict(code=-32603 if status==429 else -32000,message='private',data=dict(statusCode=status)))))
elif mode=='error':
    print(json.dumps(dict(jsonrpc='2.0',id=4,error=dict(code=-32000,message='private'))))
elif mode=='denied':
    for method in ('session/request_permission','fs/read_text_file','terminal/create','web/fetch','unknown'):
        request_id=4 if method=='session/request_permission' else 'abc'
        print(json.dumps(dict(jsonrpc='2.0',method='unknown_notification')),flush=True)
        print(json.dumps(dict(jsonrpc='2.0',id=request_id,method=method)),flush=True)
        v=json.loads(input())
        assert v['jsonrpc']=='2.0' and v['id']==request_id
        if method=='session/request_permission':
            assert v['result']==dict(outcome=dict(outcome='cancelled'))
        else: assert v['error']==dict(code=-32601,message='Method not found')
    reply(4,stopReason='end_turn')
else:
    if mode=='bridge': update('tool_call')
    update('agent_thought_chunk')
    update('agent_message_chunk')
    reply(4,stopReason='end_turn',usage=dict(outputTokens=21,inputTokens=50))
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
    let work = dir.path().join("work");
    std::fs::create_dir(&work).unwrap();
    if engine == ChatEngine::Kilo {
        std::fs::write(
            dir.path().join("kilo-free.json"),
            r#"["kilo/openrouter/free","kilo/kilo-auto/free"]"#,
        )
        .unwrap();
    }
    cmd.current_dir(work).args([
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
        (mode != "default").then(|| model.into()),
        Some(if mode == "effort" {
            let mut p = super::super::engine::Prompt::from("hello");
            p.effort = Some("high".into());
            p
        } else if mode == "image" {
            super::super::engine::Prompt::fixture("hello")
        } else {
            "hello".into()
        }),
    )
    .unwrap();
    assert!(matches!(s.next(WAIT), Ok(Some(Event::Started { .. }))));
    s
}

#[test]
fn catalog_never_prompts_and_only_offers_public_models() {
    let dir = tempfile::tempdir().unwrap();
    let rows = probe(ENGINE, command(&dir, "catalog"), None, false).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, "opencode/example");
    assert!(!registry::models::valid(ChatEngine::Claude, &rows[0].id));
    assert!(!registry::models::valid(ChatEngine::Codex, &rows[0].id));
    let entry = ENGINE.entry().unwrap();
    assert!(entry.stream && entry.tools && !entry.resume);
    assert_eq!(entry.destination, "opencode");
    assert!(serde_json::from_str::<ChatEngine>(r#""freebuff""#).is_err());
}

#[test]
fn private_bridge_and_chat_only_stream_the_same_text() {
    for mode in ["bridge", "chat"] {
        let mut s = session(mode);
        if mode == "bridge" {
            assert!(matches!(s.next(WAIT), Ok(Some(Event::Activity("tool")))));
            assert!(matches!(s.next(WAIT), Ok(Some(Event::Step { .. }))));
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
    client_refused(session("denied"));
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
        assert!(matches!(s.next(WAIT), Ok(Some(Event::Step { .. }))));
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
        s.cancel().unwrap();
        Box::new(s).end(WAIT).unwrap();
        terminal_error(for_engine(engine, "error", model));
        client_refused(for_engine(engine, "denied", model));
    }
    for model in ["kilo/../foo", "kilo/--bad", "kilo/", "openai/foo"] {
        assert!(!registry::models::valid(ChatEngine::Kilo, model));
    }
}

#[test]
fn kilo_confirms_default_and_saved_choice_independently_of_order() {
    for (mode, id) in [("default", KILO_DEFAULT), ("chat", "kilo/openrouter/free")] {
        let session = for_engine(ChatEngine::Kilo, mode, id);
        assert_eq!(session.model.as_deref(), Some(id));
    }
}

#[test]
fn kilo_provider_errors_offer_another_model() {
    for mode in ["missing", "overload"] {
        terminal_error(for_engine(ChatEngine::Kilo, mode, KILO_DEFAULT));
    }
    let mut limited = for_engine(ChatEngine::Kilo, "limited", KILO_DEFAULT);
    assert!(matches!(
        limited.next(WAIT),
        Ok(Some(Event::Ended(Outcome::Failed(reason)))) if reason == "quota_exhausted"
    ));
    Box::new(limited).end(WAIT).unwrap();
}

#[test]
fn kilo_intersects_current_free_flags_with_safe_acp_ids() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("kilo-free.json");
    let cwd = dir.path().join("work");
    let mut options = vec![json!({"value":"kilo/paid/model:free"}); 160];
    let long = format!("kilo/foo/{}", "x".repeat(56));
    let unsafe_id = "kilo/~recursive/flint-latest:free";
    let free = "kilo/stealth/glyph-cluster";
    let suffix = "kilo/prime-intellect/intellect-4:free";
    for value in [free, suffix, free, unsafe_id, &long, KILO_DEFAULT] {
        options.push(json!({"value":value}));
    }
    let config = json!({"options":options});
    let read = || catalog(ChatEngine::Kilo, &config, cwd.to_str().unwrap());
    assert_eq!(read().unwrap_err(), STALE);
    let flags = [
        free,
        suffix,
        unsafe_id,
        &long,
        KILO_DEFAULT,
        "kilo/gone/model",
    ];
    std::fs::write(&file, serde_json::to_vec(&flags).unwrap()).unwrap();
    let models = read().unwrap();
    assert_eq!(
        models.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
        [free, suffix, KILO_DEFAULT]
    );
    std::fs::write(&file, "[]").unwrap();
    assert_eq!(read().unwrap_err(), STALE);
}

#[test]
fn kilo_never_prompts_a_paid_or_vanished_model() {
    for selected in [Some("kilo/paid/model:free"), Some("kilo/gone/model"), None] {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        std::fs::create_dir(&work).unwrap();
        std::fs::write(
            dir.path().join("kilo-free.json"),
            r#"["kilo/openrouter/free"]"#,
        )
        .unwrap();
        let mut cmd = Command::new("/usr/bin/python3");
        let script = FIXTURE
            .replace("opencode/example", "kilo/openrouter/free")
            .replace("'other/model'", "'kilo/paid/model:free'");
        cmd.current_dir(work).args(["-I", "-c", &script, "catalog"]);
        let mut session = Session::open(
            ChatEngine::Kilo,
            cmd,
            None,
            Some(dir),
            selected.map(String::from),
            Some("hello".into()),
        )
        .unwrap();
        assert!(matches!(session.next(WAIT),Err(e) if e == STALE));
    }
}

fn client_refused(mut s: Session) {
    assert!(matches!(
        s.next(WAIT),
        Ok(Some(Event::Ended(Outcome::Completed)))
    ));
    Box::new(s).end(WAIT).unwrap();
}
fn terminal_error(mut s: Session) {
    let expected = if s.engine == ChatEngine::Kilo {
        STALE
    } else {
        "login_required"
    };
    assert!(matches!(
        s.next(WAIT),
        Ok(Some(Event::Ended(Outcome::Failed(reason)))) if reason == expected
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
    let rows = catalog(ChatEngine::CommandCode, &json!({"options": options}), "").unwrap();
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
            failure(
                &json!({"code":-32603,"message":"403 MODEL_NOT_IN_PLAN: Example available in Provider and above plans or extra on demand usage"})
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

#[test]
fn all_acp_adapters_deliver_images_and_effort_after_confirmation() {
    for (engine, id) in [
        (ChatEngine::Kilo, "kilo/kilo-auto/free"),
        (ChatEngine::Antigravity, "gemini-model"),
        (ChatEngine::CommandCode, "recursive/flint-v1.1:free"),
        (ChatEngine::OpenCode, "opencode/example"),
    ] {
        for mode in ["image", "effort"] {
            let mut s = for_engine(engine, mode, id);
            assert!(matches!(
                s.next(WAIT),
                Ok(Some(Event::Activity("thinking")))
            ));
            assert!(matches!(s.next(WAIT), Ok(Some(Event::Delta { .. }))));
            assert!(matches!(
                s.next(WAIT),
                Ok(Some(Event::Ended(Outcome::Completed)))
            ));
            assert_eq!(s.stats().unwrap().output, 21);
        }
    }
}
#[test]
fn missing_image_capability_fails_before_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Session::open(
        ENGINE,
        command(&dir, "chat"),
        None,
        Some(dir),
        None,
        Some(super::super::engine::Prompt::fixture("hello")),
    )
    .unwrap();
    assert!(matches!(s.next(WAIT),Err(e) if e=="images_unsupported"));
}

#[test]
fn selected_model_probe_and_refusal_do_not_send_prompt() {
    let dir = tempfile::tempdir().unwrap();
    let model = Some("opencode/example".to_owned());
    let rows = probe(ENGINE, command(&dir, "probe"), model.clone(), false).unwrap();
    assert_eq!(rows[0].efforts, ["low", "high"]);
    assert_eq!(rows[0].default_effort.as_deref(), Some("low"));
    let mut p = super::super::engine::Prompt::from("hello");
    p.effort = Some("high".into());
    let mut s = Session::open(
        ENGINE,
        command(&dir, "refuse"),
        None,
        Some(dir),
        model,
        Some(p),
    )
    .unwrap();
    assert!(matches!(s.next(WAIT),Err(e) if e=="effort_refused"));
}

#[test]
fn a_working_turn_outlives_the_limit_and_a_silent_one_ends() {
    for (engine, model) in [
        (ChatEngine::Kilo, "kilo/kilo-auto/free"),
        (ChatEngine::Antigravity, "gemini-model"),
        (ChatEngine::CommandCode, "deepseek/deepseek-v4.1-flash"),
    ] {
        let mut s = for_engine(engine, "slow", model);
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

        let mut s = for_engine(engine, "mute", model);
        assert!(!s.silent());
        s.deadline = Instant::now();
        assert!(s.next(Duration::from_millis(40)).is_err());
        assert_eq!(s.cause(), Some("engine_silent"));
    }
}
