use super::super::{
    access::DELEGATE_RULE, context, engine::EngineEvent, CONTEXT_BYTES, INPUT_BYTES,
};
use super::*;
use crate::modules::agent_adapters::reach::TASK_RULES;
use std::{fs, time::Duration};

// A fake process acknowledges the prompt only after decoding both strings.
// Repeated escapes stress the nested JSON frame on ACP.
const FAKE: &str = r#"#!/usr/bin/python3 -I
import json,sys
def read(): return json.loads(input())
def send(**v): print(json.dumps(v),flush=True)
def reply(i,**r): send(jsonrpc='2.0',id=i,result=r)
context='\\'*(96*1024-4)+'😀'
user='"'*(32*1024)
model='MODEL'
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
    assert json.loads(json.loads(input())['message']['content'][0]['text'])==dict(context=context,user=user)
    send(type='system',subtype='init',session_id='synthetic',permissionMode='dontAsk',
         tools=[],plugins=[],mcp_servers=[],claude_code_version='2.1.358' if model=='claude' else '99.0.0')
else:
    read()
    reply(1,protocolVersion=1,agentCapabilities={})
    read()
    options=[dict(id='model',currentValue=model,options=[dict(value=model)])]
    reply(2,sessionId='fixture',configOptions=options)
    assert read()['method']=='session/set_config_option'
    reply(3,configOptions=options)
    assert json.loads(read()['params']['prompt'][0]['text'])==dict(context=context,user=user)
    reply(4,stopReason='end_turn')
"#;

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
        for full in [false, true] {
            let bin = tempfile::tempdir().unwrap();
            let program = bin.path().join("fake");
            fs::write(&program, FAKE.replace("MODEL", model)).unwrap();
            fs::set_permissions(&program, fs::Permissions::from_mode(0o700)).unwrap();
            let dir = tempfile::tempdir().unwrap();
            let cmd = command(&program, dir.path(), None);
            let context = "\\".repeat(CONTEXT_BYTES - 4) + "😀";
            let input = super::super::engine::Prompt::from("\"".repeat(INPUT_BYTES).as_str());
            let mut stream: Box<dyn Stream> = match engine {
                ChatEngine::Codex if full => Box::new(
                    codex::protocol::Session::open(
                        codex::process::Transport::owned(cmd).unwrap(),
                        true,
                        None,
                        context,
                        input,
                    )
                    .unwrap(),
                ),
                ChatEngine::Codex => {
                    codex::launcher::launch(&program, dir, None, None, context, input).unwrap()
                }
                ChatEngine::Claude | ChatEngine::OpenClaude if full => claude::process::full(
                    cmd,
                    dir,
                    None,
                    None,
                    context,
                    input,
                    engine == ChatEngine::OpenClaude,
                )
                .unwrap(),
                ChatEngine::Claude => {
                    claude::process::launch(&program, dir, None, None, context, input, None)
                        .unwrap()
                }
                ChatEngine::OpenClaude => {
                    claude::process::launch_open(&program, dir, None, None, context, input).unwrap()
                }
                _ => {
                    let choice = Some(model.to_owned());
                    if full {
                        acp::full(engine, cmd, dir, None, choice, context, input).unwrap()
                    } else {
                        fs::create_dir(dir.path().join("work")).unwrap();
                        fs::write(dir.path().join("kilo-free.json"), format!(r#"["{model}"]"#))
                            .unwrap();
                        acp::open_prompt(engine, program, dir, None, choice, context, input)
                            .unwrap()
                    }
                }
            };
            let first = stream.next(Duration::from_secs(5));
            assert!(
                matches!(first, Ok(Some(EngineEvent::Started { .. }))),
                "{model} full={full}: {:?}",
                first.err()
            );
            if model.contains('/') || model == "gemini-model" {
                assert!(
                    matches!(
                        stream.next(Duration::from_secs(5)),
                        Ok(Some(EngineEvent::Ended(_)))
                    ),
                    "{model} full={full}"
                );
            }
        }
    }
}

#[test]
fn only_full_access_with_workers_sends_small_repo_work_to_a_worker() {
    let prompt = |full, mcp| {
        let policy = context::Policy {
            full,
            mcp,
            ..Default::default()
        };
        context::empty(&policy, "")
    };
    let text = prompt(true, true);
    // It overrules the shared small-work exception, so it must come later.
    let shared = text.find("directly only if it is small").unwrap();
    assert!(shared < text.find(DELEGATE_RULE).unwrap());
    for part in [
        "small work is no exception",
        "repo read",
        "git",
        "script",
        "test",
        "edit",
        "idle one",
        "explicitly asks",
    ] {
        assert!(DELEGATE_RULE.contains(part), "{part}");
    }
    for (full, mcp) in [(true, false), (false, true), (false, false)] {
        assert!(!prompt(full, mcp).contains(DELEGATE_RULE));
    }
    assert!(prompt(true, false).contains("do the work yourself"));
    assert!(!TASK_RULES.contains("In this chat"));
}
