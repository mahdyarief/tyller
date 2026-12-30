# Invoked as an isolated Python program. The Rust host prepends constants for
# the pinned executable, profile directory, provider and selected launch mode.
import json
import os
import pathlib
import socket
import subprocess
import sys
import threading

root = pathlib.Path(__file__).resolve().parent
work = root / 'work'
provider = root / 'home' / ('.' + ENGINE)
login = 'auth.json' if ENGINE == 'codex' else '.credentials.json'
proxy = 'http://127.0.0.1:39964'
endpoints = ({b'chatgpt.com:443', b'api.openai.com:443'} if ENGINE == 'codex'
             else {b'api.anthropic.com:443', b'platform.claude.com:443'})


# OpenCode uses only its built-in public catalogue, never a host profile.
acp = ENGINE == 'opencode'
if acp:
    endpoints = {b'opencode.ai:443'}


def pipe(source, destination):
    try:
        while data := source.read(16384):
            while data:
                written = destination.write(data)
                if not written:
                    return
                data = data[written:]
    except OSError:
        pass


def bridge(conn):
    with conn, os.fdopen(3, 'rb', 0) as reader, os.fdopen(4, 'wb', 0) as writer:
        threading.Thread(target=pipe, args=(conn.makefile('rb', 0), writer),
                         daemon=True).start()
        pipe(reader, conn.makefile('wb', 0))


def tunnel(conn):
    with conn:
        conn.settimeout(60)
        request = bytearray()
        while not request.endswith(b'\r\n\r\n') and len(request) < 4096:
            byte = conn.recv(1)
            if not byte:
                return
            request.extend(byte)
        words = bytes(request).split(b'\r\n')[0].split()
        if len(words) != 3 or words[0] != b'CONNECT' or words[1] not in endpoints:
            conn.sendall(b'HTTP/1.1 403 Forbidden\r\n\r\n')
            return
        host, port = words[1].decode().rsplit(':', 1)
        with socket.create_connection((host.strip('[]'), int(port)), 60) as peer:
            conn.sendall(b'HTTP/1.1 200 Connection established\r\n\r\n')
            threading.Thread(target=pipe, args=(conn.makefile('rb', 0), peer.makefile('wb', 0)),
                             daemon=True).start()
            pipe(peer.makefile('rb', 0), conn.makefile('wb', 0))


def listen(name, handler):
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(str(root / name))
    listener.listen(12)

    def serve():
        with listener:
            while True:
                client, _ = listener.accept()
                if handler is bridge:
                    handler(client)
                    return
                threading.Thread(target=handler, args=(client,), daemon=True).start()

    threading.Thread(target=serve, daemon=True).start()


def arguments():
    args = sys.argv[1:]
    if acp:
        if args[-1:] != ['acp']:
            sys.exit(2)
        return args
    if ENGINE == 'claude':
        # The host constructs the entire argument vector, including a validated model.
        if args[:2] != ['-p', '--disable-slash-commands'] or '--continue' in args:
            sys.exit(2)
        return args
    if args != ['app-server', '--stdio']:
        sys.exit(2)
    args.extend(['-c', 'web_search="disabled"', '-c', 'approval_policy="never"',
                 '-c', 'sandbox_mode="read-only"', '-c', 'apps._default.enabled=false'])
    for feature in (
        'shell_tool shell_snapshot shell_snapshot_v2 unified_exec hooks plugins apps '
        'multi_agent remote_plugin external_agent_memory_import mcp_connection_sharing '
        'mcp_lazy_stdio_startup skill_mcp_dependency_install tool_call_mcp_elicitation '
        'guardian_approval in_app_browser tool_suggest plugin_sharing code_mode '
        'code_mode_only code_mode_only_strict_3p_tools code_mode_tool_search '
        'non_prefixed_mcp_tool_names goals image_generation view_image incremental_tools '
        'incremental_tools_legacy multi_agent_v2 multi_agent_v2_dynamic_tools '
        'multi_agent_mode runtime_agent_instances'
    ).split():
        args.extend(['--disable', feature])
    return args


def command(confined, probe):
    env = {'LANG': 'C.UTF-8'}
    if acp:
        if not confined:
            sys.exit(2)
        env.update(OPENCODE_DISABLE_AUTOUPDATE='true', OPENCODE_DISABLE_MODELS_FETCH='true')
    if ENGINE == 'claude':
        for key in ('CLAUDE_CODE_DISABLE_AUTO_MEMORY', 'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC',
                    'DISABLE_AUTOUPDATER', 'DISABLE_ERROR_REPORTING'):
            env[key] = '1'
    args = ['--version'] if probe else arguments()
    # The host names the rules by their place in the sandbox.
    rules = root / 'rules'
    if not confined:
        args = [arg.replace('/etc/tyller/', f'{rules}/') for arg in args]
        env.update(HOME=str(provider.parent), PATH=str(root), TMPDIR=str(root / 'tmp'))
        if not probe:
            (provider / login).symlink_to(pathlib.Path(PROFILE) / login)
        return [BINARY, *args], env

    env.update(HOME='/home/test', PATH='/bin', TMPDIR='/tmp', PWD=str(work))
    for key in ('HTTPS_PROXY', 'HTTP_PROXY', 'https_proxy', 'http_proxy'):
        env[key] = proxy
    cmd = ['/usr/bin/bwrap', '--unshare-all', '--unshare-user', '--unshare-pid',
           '--unshare-net', '--new-session', '--cap-drop', 'ALL', '--die-with-parent',
           '--clearenv', '--dir', '/etc', '--dir', '/home/test', '--dev', '/dev',
           '--tmpfs', '/tmp', '--chdir', str(work), '--symlink', 'usr/lib', 'lib',
           '--symlink', 'usr/lib64', 'lib64', '--dir', '/home/test/.' + ENGINE]
    for name, value in env.items():
        cmd.extend(['--setenv', name, value])
    # Never expose host procfs to the Bun runtime or its standalone child.
    cmd.extend(['--proc', '/proc', '--remount-ro', '/proc'] if acp
               else ['--ro-bind', '/proc', '/proc'])
    for path in ('/usr/lib', '/usr/lib64', '/usr/bin/bwrap', '/etc/ssl/certs', str(work)):
        cmd.extend(['--ro-bind', path, '/bin/bwrap' if path == '/usr/bin/bwrap' else path])
    for src, dest in ((root / 'guard', '/guard'), (root / 'guard', '/bin/tyller-bridge'),
                      (BINARY, '/bin/' + ENGINE), (provider if acp else PROFILE, '/private'),
                      (root / 'bridge', '/bridge'), (root / 'transport', '/transport')):
        cmd.extend(['--ro-bind', str(src), dest])
    if rules.is_dir():  # The guard lets the engine read /etc, not a new root folder.
        cmd.extend(['--ro-bind', str(rules), '/etc/tyller'])
    if ENGINE == 'codex':
        helper = pathlib.Path(BINARY).with_name('codex-code-mode-host')
        cmd.extend(['--ro-bind', str(helper), '/bin/codex-code-mode-host'])
    if acp:
        config = root / 'opencode.json'
        added = rules / 'config.json'
        config.write_text(json.dumps((json.loads(added.read_text()) if added.exists() else {}) | {
            'permissions': [
                {'action': '*', 'resource': '*', 'effect': 'deny'},
                {'action': 'tyller_*', 'resource': '*', 'effect': 'allow'},
            ],
            'policies': [
                {'action': 'tool.use', 'resource': '*', 'effect': 'deny'},
                {'action': 'tool.use', 'resource': 'tyller_*:*', 'effect': 'allow'},
                {'action': 'provider.use', 'resource': '*', 'effect': 'deny'},
                {'action': 'provider.use', 'resource': 'opencode', 'effect': 'allow'},
            ],
        }))
        cmd.extend(['--ro-bind', str(config), '/etc/opencode/opencode.json'])
    else:
        cmd.extend(['--symlink', '/private/' + login, '/home/test/.' + ENGINE + '/' + login])
    return [*cmd, '--', '/guard', str(work), '/bin/' + ENGINE, *args], {}


def main():
    if pathlib.Path.cwd() != work or any(work.iterdir()):
        return 2
    provider.mkdir(parents=True, mode=0o700)
    (root / 'tmp').mkdir(mode=0o700)
    probe = MODE == 'probe'
    if probe:
        # No grant or model input. Bind dummy sockets for the full mount test.
        sockets = [socket.socket(socket.AF_UNIX) for _ in range(2)]
        for sock, name in zip(sockets, ('bridge', 'transport')):
            sock.bind(str(root / name))
        for confined in ((True,) if acp else (True, False)):
            if confined and not (root / 'guard').exists():
                continue
            cmd, env = command(confined, True)
            try:
                result = subprocess.run(cmd, env=env, stdin=subprocess.DEVNULL, timeout=6,
                                        stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
            except (OSError, subprocess.TimeoutExpired):
                continue
            if result.returncode == 0 and result.stdout.strip() == VERSION.encode():
                return 0 if confined else 10
        return 2
    listen('bridge', bridge)
    if MODE == 'confined':
        listen('transport', tunnel)
    cmd, env = command(MODE == 'confined', False)
    if ENGINE == 'openclaude' and (root / 'provider.env').exists():
        return run_profile(cmd, env)
    return subprocess.call(cmd, env=env, stderr=subprocess.DEVNULL, close_fds=True)


sys.excepthook = lambda *_: None
threading.excepthook = lambda *_: None
sys.exit(main())
