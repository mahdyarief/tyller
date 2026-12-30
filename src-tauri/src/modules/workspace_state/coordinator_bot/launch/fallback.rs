use super::super::engine::{EngineEvent as Event, Outcome};
use super::*;
use std::time::Duration;

// The fake interpreter is absent in the minimal namespace. Its version
// check can succeed only in the fallback profile.
const FAKE: &str = r#"#!/usr/bin/python3 -I
import json,os,subprocess,sys
if sys.argv[1:]==['--version']:
    print('2.1.358 (Claude Code)')
    sys.exit()
args=sys.argv[1:]
def value(key):
    return args[args.index(key)+1]
assert value('--tools')=='' and value('--setting-sources')==''
assert '--strict-mcp-config' in args and '--no-session-persistence' in args
assert value('--permission-mode')=='dontAsk' and value('--permission-prompts')=='none'
assert json.loads(value('--mcp-config'))==dict(mcpServers=dict(tyller=dict(command='tyller-bridge',args=[])))
assert not os.listdir('.') and os.path.dirname(os.environ['HOME'])==os.path.dirname(os.getcwd())
assert set(os.environ)<=set('PATH HOME TMPDIR LANG LC_CTYPE DISABLE_ERROR_REPORTING DISABLE_AUTOUPDATER CLAUDE_CODE_DISABLE_AUTO_MEMORY CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC'.split())
assert json.loads(input())['message']['content'][0]['text']=='hello'
assert open(sys.argv[sys.argv.index('--append-system-prompt-file')+1]).read()==''
relay=subprocess.Popen(['tyller-bridge'],stdin=subprocess.PIPE,stdout=subprocess.PIPE)
relay.stdin.write(b'ping\n')
relay.stdin.flush()
assert relay.stdout.readline()==b'ping\n'
relay.terminate()
relay.wait()
print(json.dumps(dict(type='system',subtype='init',session_id='synthetic',claude_code_version='2.1.358',permissionMode='dontAsk',plugins=[],mcp_servers=[dict(name='tyller',status='connected')],tools=['mcp__tyller__task_list'])))
print(json.dumps(dict(type='result',subtype='success',is_error=False,session_id='synthetic',result='ok')))
"#;

#[test]
fn fallback_uses_fresh_home_and_only_the_private_relay() {
    let dir = tempfile::tempdir().unwrap();
    let binary = dir.path().join("fake");
    fs::write(&binary, FAKE).unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o700)).unwrap();
    let mut profile = Profile::installed(ChatEngine::Claude).unwrap();
    profile.binary = binary;
    profile.profile = dir.path().to_owned();
    profile.digest = format!("{:x}", Sha256::digest(FAKE));
    assert_eq!(profile.probe(), Some(Mode::Cli));
    profile.version = "different version";
    assert_eq!(profile.probe(), None);
    profile.version = "2.1.358 (Claude Code)";
    let (program, root) = profile.stage("cli").unwrap();
    let bridge = codex::launcher::Bridge(
        Command::new("/bin/cat")
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut stream = claude::process::launch(
        &program,
        root,
        Some(bridge),
        None,
        String::new(),
        "hello".into(),
        None,
    )
    .unwrap();
    let timeout = Duration::from_secs(4);
    assert!(matches!(
        stream.next(timeout),
        Ok(Some(Event::Started { .. }))
    ));
    assert!(matches!(
        stream.next(timeout),
        Ok(Some(Event::FinalText { .. }))
    ));
    assert!(matches!(
        stream.next(timeout),
        Ok(Some(Event::Ended(Outcome::Completed)))
    ));
    stream.end(timeout).unwrap();
}

const SERVICE_PATH:&str="/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin:/usr/games:/usr/local/games:/snap/bin";
const CHAT: &str = r#"#!/usr/bin/python3 -I
import json,os,sys
codex=sys.argv[0].endswith('/codex')
if sys.argv[1:]==['--version']:
    print('codex-cli 0.180.0' if codex else '2.1.358 (Claude Code)')
    sys.exit()
assert not os.listdir('.') and os.environ['PATH']==os.path.dirname(os.getcwd())
def send(**v):
    print(json.dumps(v),flush=True)
def read():
    return json.loads(input())
if codex:
    assert sys.argv[1:3]==['app-server','--stdio']
    assert read()['method']=='initialize'
    send(id=1,result=dict(userAgent='tyller/0.180.0'))
    assert read()['method']=='initialized'
    assert read()['method']=='model/list'
    send(id=5,result=dict(data=[dict(model='listed',isDefault=True,hidden=False)]))
    config=read()['params']['config']
    assert config['mcp_servers']=={} and not any(k.startswith('mcp_servers.') for k in config)
    send(id=2,result=dict(thread=dict(id='t'),model='listed',instructionSources=[],sandbox=dict(type='readOnly',networkAccess=False),approvalPolicy='never'))
    assert read()['method']=='mcpServerStatus/list'
    send(id=6,result=dict(data=[]))
    assert read()['method']=='turn/start'
    send(id=3,result=dict(turn=dict(id='u')))
    send(method='item/completed',params=dict(threadId='t',turnId='u',item=dict(type='agentMessage',id='a',text='ok')))
    send(method='turn/completed',params=dict(threadId='t',turn=dict(id='u',status='completed')))
else:
    assert '--allowedTools' not in sys.argv and '--strict-mcp-config' in sys.argv
    assert json.loads(sys.argv[sys.argv.index('--mcp-config')+1])==dict(mcpServers={})
    assert json.loads(input())['message']['content'][0]['text']=='hello'
    assert open(sys.argv[sys.argv.index('--append-system-prompt-file')+1]).read()==''
    send(type='system',subtype='init',session_id='synthetic',claude_code_version='2.1.358',permissionMode='dontAsk',plugins=[],mcp_servers=[],tools=[])
    send(type='result',subtype='success',is_error=False,session_id='synthetic',result='ok')
"#;

#[test]
fn service_path_probe_and_manual_chat_agree() {
    if std::env::var_os("TYLLER_SERVICE_FIXTURE").is_none() {
        let home = tempfile::tempdir().unwrap();
        assert!(Command::new(std::env::current_exe().unwrap())
            .arg("launch::fallback::service_path_probe_and_manual_chat_agree")
            .env_clear()
            .env("HOME", home.path())
            .env("TMPDIR", home.path())
            .env("PATH", SERVICE_PATH)
            .env("TYLLER_SERVICE_FIXTURE", "1")
            .current_dir(home.path())
            .status()
            .unwrap()
            .success());
        return;
    }
    let put = |p: &std::path::Path| {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        use std::io::Write;
        fs::File::create_new(p)
            .unwrap()
            .write_all(CHAT.as_bytes())
            .unwrap();
        fs::set_permissions(p, fs::Permissions::from_mode(0o700)).unwrap();
    };
    for engine in [ChatEngine::Codex, ChatEngine::Claude] {
        let mut profile = Profile::installed(engine).unwrap();
        assert!(profile.binary.starts_with(dirs::home_dir().unwrap()));
        put(&profile.binary);
        profile.digest = format!("{:x}", Sha256::digest(CHAT));
        if engine == ChatEngine::Codex {
            assert!(profile.probe().is_none());
            put(&profile.binary.with_file_name("codex-code-mode-host"));
            profile.helper_digest = profile.digest.clone();
        }
        assert_eq!(profile.probe(), Some(Mode::Cli));
        let (program, root) = profile.stage("cli").unwrap();
        let mut stream = match engine {
            ChatEngine::Codex => {
                codex::launcher::launch(&program, root, None, None, String::new(), "hello".into())
            }
            ChatEngine::Claude => claude::process::launch(
                &program,
                root,
                None,
                None,
                String::new(),
                "hello".into(),
                None,
            ),
            _ => unreachable!(),
        }
        .unwrap();
        let wait = Duration::from_secs(4);
        assert!(matches!(stream.next(wait), Ok(Some(Event::Started { .. }))));
        assert!(matches!(stream.next(wait),Ok(Some(Event::FinalText{text,..})) if text=="ok"));
        assert!(matches!(
            stream.next(wait),
            Ok(Some(Event::Ended(Outcome::Completed)))
        ));
        stream.end(wait).unwrap();
        fs::remove_file(&profile.binary).unwrap();
        assert_eq!(profile.probe(), None);
    }
}
