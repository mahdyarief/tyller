use super::super::{
    acp, claude, codex,
    engine::EngineEvent,
    instructions::{Instructions, Slot},
    registry::fixture,
    CONTEXT_BYTES, INPUT_BYTES,
};
use super::*;
use std::{fs, time::Duration};

// A fake process acknowledges the prompt only after decoding both strings.
// Repeated escapes stress the nested JSON frame on ACP.
const FAKE: &str = r#"#!/usr/bin/python3 -I
import json,os,sys
def read(): return json.loads(input())
def send(**v): print(json.dumps(v),flush=True)
def reply(i,**r): send(jsonrpc='2.0',id=i,result=r)
context='\\'*(96*1024-4)+'😀'
user='"'*(32*1024)
MODEL,RULES,FULL,OLD,CONFIG=json.loads(SETUP)
model=MODEL
# The question of the host whether this version knows the option.
if '/tyller-no-such-file' in sys.argv:
    print('error: unknown option' if OLD else 'not found: /tyller-no-such-file')
    sys.exit(1)
if model=='codex':
    read()
    reply(1,userAgent='tyller/0.180.0')
    read()
    read()
    reply(5,data=[dict(model='fixture',isDefault=True,hidden=False)])
    p=read()['params']
    assert p['developerInstructions'].endswith(context)
    full=p['sandbox']=='danger-full-access'
    reply(2,thread=dict(id='t'),model='fixture',instructionSources=[],approvalPolicy='never',
          sandbox=dict(type='dangerFullAccess' if full else 'readOnly',networkAccess=False))
    if not full:
        assert read()['method']=='mcpServerStatus/list'
        reply(6,data=[])
    assert read()['params']['input'][0]['text']==user
    reply(3,turn=dict(id='u'))
elif model in ('claude','openclaude'):
    option='--append-system-prompt-file'
    text=json.loads(input())['message']['content'][0]['text']
    if option in sys.argv:
        path=sys.argv[sys.argv.index(option)+1]
        if path.startswith('/etc/tyller/'): path=RULES+path[len('/etc/tyller/'):]
        assert text==user and open(path,newline='').read()==context
    else: assert json.loads(text)==dict(context=context,user=user)
    send(type='system',subtype='init',session_id='synthetic',permissionMode='dontAsk',
         tools=[],plugins=[],mcp_servers=[],claude_code_version='2.1.358' if model=='claude' else '99.0.0')
else:
    read()
    vendor=dict(_meta=dict(antigravity=dict(systemPrompt=dict(append=True)))) if model=='gemini-model' and not OLD else {}
    reply(1,protocolVersion=1,agentCapabilities=vendor)
    params=read()['params']
    options=[dict(id='model',currentValue=model,options=[dict(value=model)])]
    held=None
    if '--rules-file' in sys.argv:
        assert sys.argv[sys.argv.index('--rules-file')+1]==(RULES if FULL else '/etc/tyller/')+'rules.txt'
        held=RULES+'rules.txt'
    if '--mod' in sys.argv:
        held=RULES+'rules.txt'
        if not OLD and FULL: open(RULES+'loaded','w').close()
    inline=os.environ.get(CONFIG) if FULL else (open(RULES+'config.json').read() if CONFIG else None)
    if inline and not OLD:
        agents=json.loads(inline)
        agent=(agents.get('agents') or agents.get('agent'))['tyller']
        reference=agent.get('system') or agent.get('prompt')
        assert agent['mode']=='primary' and reference=='{file:'+(RULES if FULL else '/etc/tyller/')+'rules.txt}'
        held=RULES+'rules.txt'
        options.append(dict(id='mode',currentValue='build',options=[dict(value='build'),dict(value='tyller')]))
    reply(2,sessionId='fixture',configOptions=options)
    if len(options)==2:
        p=read()['params']
        assert p==dict(sessionId='fixture',configId='mode',value='tyller')
        options[1]['currentValue']='tyller'
        reply(7,configOptions=options)
    assert read()['method']=='session/set_config_option'
    reply(3,configOptions=options)
    text=read()['params']['prompt'][0]['text']
    if OLD: assert json.loads(text)==dict(context=context,user=user)
    else:
        assert text==user
        if held: assert open(held,newline='').read()==context
        else: assert params['_meta']==dict(antigravity=dict(systemPrompt=dict(append=context)))
    reply(4,stopReason='end_turn')
"#;

/// One turn with the largest context. `old` stands for a version without the slot.
fn deliver(engine: ChatEngine, model: &str, full: bool, old: bool) {
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("fake");
    let dir = tempfile::tempdir().unwrap();
    let rules = format!("{}/rules/", dir.path().display());
    let config = match engine.entry().unwrap().instructions {
        Some(Slot::Agent(name, _)) => *name,
        _ => "",
    };
    let setup = serde_json::json!([model, rules, full, old, config]).to_string();
    let fake = FAKE.replace("SETUP", &format!("{setup:?}"));
    fs::write(&program, fake).unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
    let context = "\\".repeat(CONTEXT_BYTES - 4) + "😀";
    let input = Prompt::from("\"".repeat(INPUT_BYTES).as_str());
    let acp = engine.entry().unwrap().acp.is_some() || engine == fixture::ENTRY.id;
    let choice = acp.then(|| model.to_owned());
    let mut stream = if full {
        (engine.entry().unwrap().full)(Launch {
            engine,
            cmd: command(&program, dir.path(), None),
            binary: program,
            dir,
            bridge: None,
            model: choice,
            context,
            input,
        })
    } else if acp {
        fs::create_dir(dir.path().join("work")).unwrap();
        fs::write(dir.path().join("kilo-free.json"), format!(r#"["{model}"]"#)).unwrap();
        acp::open_prompt(engine, program, dir, None, choice, context, input)
    } else if engine == ChatEngine::Codex {
        codex::launcher::launch(&program, dir, None, None, context, input)
    } else if engine == ChatEngine::Claude {
        claude::process::launch(&program, dir, None, None, context, input, None)
    } else {
        claude::process::launch_open(&program, dir, None, None, context, input)
    }
    .unwrap();
    let case = format!("{model} full={full} old={old}");
    let first = stream.next(Duration::from_secs(5));
    assert!(
        matches!(first, Ok(Some(EngineEvent::Started { .. }))),
        "{case}: {:?}",
        first.err()
    );
    if acp {
        let last = stream.next(Duration::from_secs(5));
        assert!(matches!(last, Ok(Some(EngineEvent::Ended(_)))), "{case}");
    }
}

#[test]
fn full_and_limited_deliver_maximum_context_intact() {
    for (engine, model) in [
        (ChatEngine::Codex, "codex"),
        (ChatEngine::Claude, "claude"),
        (ChatEngine::OpenClaude, "openclaude"),
        (ChatEngine::OpenCode, "opencode/example"),
        (ChatEngine::Kilo, "kilo/kilo-auto/free"),
        (ChatEngine::CommandCode, "recursive/flint-v1.1:free"),
        (ChatEngine::Antigravity, "gemini-model"),
    ] {
        let slot = engine.entry().unwrap().instructions.unwrap();
        for full in [false, true] {
            deliver(engine, model, full, false);
            // Limited runs only a version whose options were verified.
            let verified = !full && matches!(slot, Slot::File(_) | Slot::Module(..));
            if !verified && !matches!(slot, Slot::Field) {
                deliver(engine, model, full, true);
            }
        }
    }
}

/// `registry/fixture.rs` declares this engine and nothing else knows it.
#[test]
fn a_made_up_engine_gets_the_rules_into_its_declared_slot() {
    for (full, old) in [(false, false), (true, false), (true, true)] {
        deliver(fixture::ENTRY.id, "small", full, old);
    }
}

#[test]
fn a_renamed_prompt_section_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let mut cmd = Command::new("/bin/true");
    let engine = ChatEngine::CommandCode;
    let rules = Instructions::place(
        engine,
        "rules".into(),
        dir.path(),
        Some(Path::new("/bin/true")),
        &mut cmd,
    )
    .unwrap();
    // Not loaded: the rules travel with the message, and there is nothing to report.
    assert!(rules.message("hi").contains("rules"));
    assert_eq!(rules.missing(), None);
    let loaded = dir.path().join("rules/loaded");
    fs::write(&loaded, "").unwrap();
    assert_eq!(rules.message("hi"), "hi");
    assert_eq!(rules.missing(), None);
    fs::write(&loaded, "approach").unwrap();
    assert_eq!(rules.missing().as_deref(), Some("approach"));
}
