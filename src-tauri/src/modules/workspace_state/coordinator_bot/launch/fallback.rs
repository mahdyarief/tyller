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
assert json.load(sys.stdin)['user']=='hello'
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
        bridge,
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
