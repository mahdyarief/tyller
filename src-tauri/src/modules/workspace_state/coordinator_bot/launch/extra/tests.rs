use super::*;

mod resolved;

/// The sandboxes on the first line, then the code that applies them.
fn applied() -> String {
    let all: serde_json::Map<_, _> = super::super::super::registry::entries()
        .filter_map(|e| Some((e.id.id().to_owned(), e.profile?.sandbox.json().into())))
        .collect();
    let base = include_str!("../supervisor.py");
    let shared = &base[base.find("def arguments():").unwrap()..base.find("def command(").unwrap()];
    format!(
        "{}\n{shared}{}",
        serde_json::Value::from(all),
        include_str!("../extra.py")
    )
}

#[test]
fn each_sandbox_is_the_reviewed_one() {
    let specs = super::super::super::registry::entries().filter_map(|e| Some((e.id, e.profile?)));
    let (mut now, mut reviewed) = (vec![], vec![]);
    for (id, spec) in specs {
        now.push((id, format!("{:x}", Sha256::digest(spec.sandbox.json()))));
        reviewed.push((id, spec.reviewed.to_owned()));
        assert_eq!(
            spec.sandbox.route,
            spec.mounts.is_some_and(|m| m.route.is_some())
        );
    }
    let text = |list: Vec<(ChatEngine, String)>| -> Vec<String> {
        list.iter()
            .map(|(id, digest)| format!("{} {digest}", id.id()))
            .collect()
    };
    assert_eq!(text(now), text(reviewed));
}

#[test]
fn changed_node_or_module_or_escaping_link_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("package");
    fs::create_dir(&pkg).unwrap();
    let module = pkg.join("cli.js");
    let node = dir.path().join("node");
    fs::write(&node, "js").unwrap();
    fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(&module, "app").unwrap();
    let expected = fingerprint(&node, &pkg).unwrap();
    fs::write(&module, "bad").unwrap();
    assert_ne!(fingerprint(&node, &pkg).unwrap(), expected);
    fs::write(&module, "app").unwrap();
    fs::write(&node, "no").unwrap();
    assert_ne!(fingerprint(&node, &pkg).unwrap(), expected);
    std::os::unix::fs::symlink(&node, pkg.join("external")).unwrap();
    assert!(fingerprint(&node, &pkg).is_err());
}
#[test]
#[ignore = "manual installed code-only digest benchmark"]
fn measure_install() {
    for e in super::super::super::registry::entries().filter(|e| mounts(e.id).is_some()) {
        let p = Profile::installed(e.id).unwrap();
        let start = std::time::Instant::now();
        assert!(p.verify());
        if e.id == ChatEngine::Kilo {
            private_binary(&p, tempfile::tempdir().unwrap().path()).unwrap();
        }
        eprintln!("{} digest {} ms", e.label, start.elapsed().as_millis());
    }
}
#[test]
fn private_snapshot_rejects_a_modified_program() {
    let dir = tempfile::tempdir().unwrap();
    let mut p = Profile::installed(ChatEngine::Claude).unwrap();
    p.binary = dir.path().join("source");
    fs::write(&p.binary, b"good").unwrap();
    p.digest = format!("{:x}", Sha256::digest(b"good"));
    let copy = private_binary(&p, dir.path()).unwrap();
    fs::write(&p.binary, b"changed").unwrap();
    assert!(Profile::matches(&copy, &p.digest));
    assert!(private_binary(&p, tempfile::tempdir().unwrap().path()).is_err());
}
#[test]
fn confined_acp_args_and_permission_rules() {
    let script = r#"
import sys, pathlib, json
root=work=provider=pathlib.Path('/fixture')
def use(name):
    global ENGINE, sandbox
    ENGINE=name
    sandbox=json.loads(SANDBOXES[name])
    exec(source,globals())
PACKAGE=LOGIN=MARKER=proxy=BINARY=''
sys.argv=['supervisor','acp']
SANDBOXES=json.loads(sys.stdin.readline())
source=sys.stdin.read()
use('kilo')
import tempfile
from unittest.mock import patch
with tempfile.TemporaryDirectory() as d, patch('http.client.HTTPSConnection') as https:
    root=pathlib.Path(d)
    rules=root/'rules'
    response=https.return_value.getresponse.return_value
    response.status=200
    response.read.return_value=json.dumps({'data':[
        dict(id='stealth/glyph-cluster', isFree=True, mayTrainOnYourPrompts=True),
        dict(id='fake/paid:free', isFree=False),
        dict(id='fake/unflagged:free'),
        dict(id='fake/string', isFree='true'),
        dict(id='fake/duplicate', isFree=True),
        dict(id='fake/duplicate', isFree=False),
        dict(id='fake/'+'a'*55, isFree=True),
    ]}).encode()
    cmd,_ = command(True,False)
    https.assert_called_once_with('ai-gateway.kilo.ai',timeout=8)
    https.return_value.request.assert_called_once_with('GET','/api/v1/models')
    assert json.loads((root/'kilo-free.json').read_text())==['kilo/stealth/glyph-cluster']
    response.status=302
    assert free_models('ai-gateway.kilo.ai','/api/v1/models','kilo/')==[]
assert cmd[-2:]==['acp','--pure'] and '--proc' in cmd
config=json.loads(cmd[cmd.index('KILO_CONFIG_CONTENT')+1])
assert config==dict(permission={'*':'deny','tyller_*':'allow'},enabled_providers=['kilo'])
assert sandbox['endpoints']==['ai-gateway.kilo.ai:443']
with tempfile.TemporaryDirectory() as d, patch('http.client.HTTPSConnection'):
    root=pathlib.Path(d)
    rules=root/'rules'
    rules.mkdir()
    # The host's part may add an agent, never loosen what this profile sets.
    (root/'rules/config.json').write_text(json.dumps(dict(agent=dict(tyller=dict(mode='primary')),permission={'*':'allow'})))
    cmd,_=command(True,False)
    config=json.loads(cmd[cmd.index('KILO_CONFIG_CONTENT')+1])
    assert config==dict(agent=dict(tyller=dict(mode='primary')),permission={'*':'deny','tyller_*':'allow'},enabled_providers=['kilo'])
    i=cmd.index('/etc/tyller')
    assert cmd[i-2:i]==['--ro-bind',str(root/'rules')]
import tempfile
with tempfile.TemporaryDirectory() as d:
    root=pathlib.Path(d)
    rules=root/'rules'
    use('antigravity')
    cmd,_=command(True,False)
    assert cmd[-4:]==['acp','--process-per-session','--disable-telemetry','--include-default-customizations=false']
    assert '--proc' not in cmd and '/proc/self/exe' in cmd
    granted=json.loads((root/'settings.json').read_text())['permissions']
    assert granted['allow']==['mcp(tyller/*)']
    assert set(granted['deny'])=={'command(*)','unsandboxed(*)','read_file(*)','write_file(*)','read_url(*)','execute_url(*)'}
    assert sandbox['endpoints']==['daily-cloudcode-pa.googleapis.com:443','oauth2.googleapis.com:443']
    PACKAGE=str(root / 'pkg')
    bundle=root / 'pkg/dist/cli.mjs'
    bundle.parent.mkdir(parents=True)
    bundle.write_text('id:"stealth/glyph-cluster:free",inputModalities:["text"],'
                      'id:"demo/photo",inputModalities:["text","image","file"],'
                      'id:"unknown:free",inputModalities:[]')
    use('commandcode')
    cmd,_=command(True,False)
    assert cmd[-2:]==['/bin/pkg/dist/index.mjs','acp']
    (root/'rules').mkdir()
    sys.argv=['supervisor','--mod','/etc/tyller/rules.mjs','acp']
    with_rules,_=command(True,False)
    sys.argv=['supervisor','acp']
    assert with_rules[-4:]==['/bin/pkg/dist/index.mjs','--mod','/etc/tyller/rules.mjs','acp']
    i=with_rules.index('/etc/tyller')
    assert with_rules[i-2:i]==['--ro-bind',str(root/'rules')]
    assert command(True,True)[0][-2:]==['/bin/pkg/dist/index.mjs','--version']
    assert cmd[cmd.index(PACKAGE)-1]=='--ro-bind'
    granted=json.loads((root/'settings.json').read_text())['permissions']
    assert granted['defaultMode']=='dont-ask' and granted['allow']==['mcp__tyller__*']
    assert {'Shell','PowerShell','WebFetch','WebSearch','Edit','Write','Read'}<=set(granted['deny'])
    assert json.loads((root/'settings.json').read_text())['tasteLearning'] is False
    assert 'vision' in granted['deny']
    assert json.loads((root/'config.json').read_text())['imageVisionEnabled'] is False
    i=cmd.index('/home/test/.commandcode/config.json')
    assert cmd[i-2:i]==['--ro-bind',str(root/'config.json')]
    assert json.loads((root/'commandcode-images.json').read_text())=={'stealth/glyph-cluster:free':False,'demo/photo':True}
    assert sandbox['endpoints']==['api.commandcode.ai:443']
"#;
    use std::io::Write;
    let mut child = Command::new("/usr/bin/python3")
        .args(["-I", "-c", script])
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(applied().as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success());
}

#[test]
fn missing_login_and_changed_install_fail_closed_for_each_layout() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for engine in [
        ChatEngine::OpenClaude,
        ChatEngine::CommandCode,
        ChatEngine::Antigravity,
        ChatEngine::Kilo,
    ] {
        let layout = mounts(engine).unwrap();
        let local = Mounts {
            copied: false,
            packed: false,
            package: layout.package,
            login: layout.login,
            unified: None,
            route: None,
            changed: AtomicBool::new(false),
        };
        assert_eq!(local.ready(root), engine == ChatEngine::Kilo);
        local.mark_changed();
        assert!(!local.ready(root));
    }
}

#[test]
fn openclaude_single_endpoint_and_secret_isolation() {
    let script = r#"
import sys, pathlib, json, tempfile, subprocess, socket
from unittest.mock import patch
SANDBOXES=json.loads(sys.stdin.readline())
source=sys.stdin.read()
with tempfile.TemporaryDirectory() as d:
    root=work=provider=pathlib.Path(d)
    ENGINE='openclaude'
    LOGIN='.openclaude/.credentials.json'
    PACKAGE=MARKER=proxy=BINARY=''
    rules=root/'rules'
    sandbox=json.loads(SANDBOXES[ENGINE])
    sys.argv=['supervisor','-p','--disable-slash-commands','--provider','anthropic']
    (root/'provider.env').write_text('OPENAI_API_KEY=fixture-secret\nOPENAI_BASE_URL=https://example.org:8443/v1\n')
    (root/'endpoint').write_text('["https","example.org",8443]')
    exec(source)
    cmd,env=command(True,False)
    assert endpoints=={b'example.org:8443'}
    assert not LOGIN and 'fixture-secret' not in str((cmd,env))
    assert '--provider-env-file' in cmd and 'anthropic' not in cmd
    for key in ('', 'local', 'none', 'dummy'):
        values['OPENAI_API_KEY'] = key
        assert run_profile(['/usr/bin/echo','{"text":"local none dummy"}'],{})==0
    key = values['OPENAI_API_KEY'] = 'fixture-secret-1234'
    assert run_profile(['/usr/bin/echo','{"text":"before fixture-secret-1234 after"}'],{})==0
    def frame(text):
        return json.dumps(dict(type='stream_event',event=dict(delta=dict(type='text_delta',text=text)))).encode()
    frames=list(redact_frames([frame('one fixture-'),frame('secret-1234 two')],key))
    assert ''.join(json.loads(f)['event']['delta']['text'] for f in frames)=='one [redacted] two'
    def answer(ip):
        return (socket.AF_INET,socket.SOCK_STREAM,6,'',(ip,8123))
    with patch.object(socket,'getaddrinfo',return_value=[answer('100.64.2.3')]) as resolve:
        addresses=private_addresses('router.tailnet.ts.net',8123)
        with patch.object(socket,'socket') as create:
            connect_private(addresses)
            create.return_value.connect.assert_called_once_with(('100.64.2.3',8123))
        assert resolve.call_count==1
    for records in [[],[answer('8.8.8.8')],[answer('127.0.0.1'),answer('8.8.8.8')]]:
        with patch.object(socket,'getaddrinfo',return_value=records):
            try:
                private_addresses('router.tailnet.ts.net',8123)
            except SystemExit:
                pass
            else:
                raise AssertionError()
    (root/'endpoint').write_text('["https","example.org",443]')
    try:
        exec(source)
    except SystemExit as e:
        assert e.code==2
    else:
        raise AssertionError()
"#;
    use std::io::Write;
    let mut child = Command::new("/usr/bin/python3")
        .args(["-I", "-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(applied().as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.matches("local none dummy").count(), 4);
    assert!(text.contains("before [redacted] after") && !text.contains("fixture-secret"));
}

#[test]
#[ignore = "requires the pinned OpenClaude package, Node and Linux engine guard"]
fn openclaude_loopback_stream_json() {
    for key in ["fixture-secret-1234", ""] {
        loopback(key);
    }
    package::clear();
}

fn loopback(key: &'static str) {
    use super::super::super::engine::{EngineEvent, Outcome};
    use std::{
        io::{BufRead, BufReader, Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };

    // Use only the installed code. Never consult the operator's profiles.
    let profile = Profile::installed(ChatEngine::OpenClaude).unwrap();
    assert_eq!(profile.probe(), Some(Mode::Confined));
    let (program, dir) = profile.stage("confined").unwrap();
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/v1", server.local_addr().unwrap());
    let model = "nm/deepseek/deepseek-v4.1-flash:free";
    provider::Route::new("openai", &endpoint, model, key)
        .unwrap()
        .stage(dir.path())
        .unwrap();
    let mock = std::thread::spawn(move || {
        let (mut socket, _) = server.accept().unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut input = BufReader::new(&socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert!(input.read_line(&mut headers).unwrap() > 0);
            assert!(headers.len() < 16384);
        }
        let headers = headers.to_ascii_lowercase();
        assert!(headers.starts_with("post /v1/chat/completions "));
        if !key.is_empty() {
            assert!(headers.contains("authorization: bearer fixture-secret-1234"));
        }
        let size: usize = headers
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap()
            .parse()
            .unwrap();
        assert!(size < 1024 * 1024);
        let mut body = vec![0; size];
        input.read_exact(&mut body).unwrap();
        let request: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(request["model"], model);
        assert_eq!(request["stream"], true);
        assert!(request["tools"].as_array().is_none_or(Vec::is_empty));
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        for (delta, finish) in [
            (serde_json::json!({"role":"assistant","content":"OK"}), None),
            (serde_json::json!({}), Some("stop")),
        ] {
            let data = serde_json::json!({"id":"chatcmpl-1","object":"chat.completion.chunk","created":1,"model":model,"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
            write!(socket, "data: {data}\n\n").unwrap();
        }
        socket.write_all(b"data: [DONE]\n\n").unwrap();
    });
    let mut stream =
        claude::process::launch_open(&program, dir, None, None, String::new(), "Say OK".into())
            .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut answered = false;
    loop {
        assert!(Instant::now() < deadline);
        match stream.next(Duration::from_millis(100)).unwrap() {
            Some(EngineEvent::FinalText { text, .. }) => answered = text == "OK",
            Some(EngineEvent::Ended(Outcome::Completed)) => break,
            Some(EngineEvent::Ended(_)) => panic!("failed turn"),
            _ => (),
        }
    }
    stream.end(Duration::from_secs(2)).unwrap();
    mock.join().unwrap();
    assert!(answered);
}
