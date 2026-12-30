# Shares the fixed relay, CONNECT filter and process lifetime with supervisor.py.
# Only Rust-generated mount names are accepted. Never import a shell environment.
endpoints = {
    'antigravity': {b'daily-cloudcode-pa.googleapis.com:443', b'oauth2.googleapis.com:443'},
    'commandcode': {b'api.commandcode.ai:443'},
    'kilo': {b'ai-gateway.kilo.ai:443'},
    'openclaude': {b'api.anthropic.com:443', b'platform.claude.com:443', b'claude.ai:443'},
}[ENGINE]


def commandcode_inputs(package):
    # Only the pinned distribution's literal catalog, never execute its JS.
    import re
    path = pathlib.Path(package) / 'dist' / 'cli.mjs'
    if path.resolve() != path or not path.is_file() or path.stat().st_size > 8 * 1024 * 1024:
        return {}
    rows = re.findall(
        r'id:"([A-Za-z0-9./:_-]{1,128})",inputModalities:(\["text"(?:,"image")?(?:,"file")?\])',
        path.read_text(encoding='utf-8'))
    return {model: 'image' in json.loads(inputs) for model, inputs in rows}


def private_addresses(host, port):
    import ipaddress
    networks = tuple(map(ipaddress.ip_network, (
        '127.0.0.0/8', '10.0.0.0/8', '172.16.0.0/12', '192.168.0.0/16',
        '100.64.0.0/10', '::1/128', 'fc00::/7')))
    answers = socket.getaddrinfo(host, port, type=socket.SOCK_STREAM)
    if not answers:
        sys.exit(2)
    for family, _, _, _, address in answers:
        ip = ipaddress.ip_address(address[0])
        if not any(ip in network for network in networks):
            sys.exit(2)
    return [(family, address) for family, _, _, _, address in answers]


def connect_private(addresses):
    # Use the original numeric sockaddr, including IPv6 scope. Never resolve
    # the hostname again between validation and connect.
    for family, address in addresses:
        peer = socket.socket(family, socket.SOCK_STREAM)
        try:
            peer.settimeout(60)
            peer.connect(address)
            return peer
        except OSError:
            peer.close()
    raise OSError('No reachable private address')


# Validate again at the network boundary. Even a changed env file cannot
# add an endpoint to this relay. HTTP goes directly to the namespace relay.
route = root / 'provider.env'
if ENGINE == 'openclaude' and route.exists():
    from urllib.parse import urlsplit
    values = dict(line.split('=', 1) for line in route.read_text().splitlines())
    base = urlsplit(values['OPENAI_BASE_URL'])
    if not base.hostname or base.username is not None or base.query or base.fragment or base.port == 0:
        sys.exit(2)
    scheme, host, port = json.loads((root / 'endpoint').read_text())
    if (scheme, host.strip('[]'), port) != (base.scheme, base.hostname, base.port or (443 if base.scheme == 'https' else 80)):
        sys.exit(2)
    LOGIN = ''
    if base.scheme == 'https':
        host = f'[{base.hostname}]' if ':' in base.hostname else base.hostname
        endpoints = {f'{host}:{base.port or 443}'.encode()}
    elif base.scheme == 'http':
        addresses = private_addresses(base.hostname, port)
        endpoints = set()
        values['OPENAI_BASE_URL'] = proxy + base.path
        route.write_text(''.join(f'{key}={value}\n' for key, value in values.items()))

        def tunnel(conn):
            with conn, connect_private(addresses) as peer:
                threading.Thread(target=pipe, args=(conn.makefile('rb', 0), peer.makefile('wb', 0)),
                                 daemon=True).start()
                pipe(peer.makefile('rb', 0), conn.makefile('wb', 0))
    else:
        sys.exit(2)


def redact_frames(lines, key):
    # Delay only a suffix which may be the beginning of a split credential.
    # The completed assistant block is independently redacted below.
    pending = None
    tail = ''
    for line in lines:
        if len(line) > 262144:
            raise ValueError('oversized frame')
        row = json.loads(line)
        delta = (row.get('event') or {}).get('delta') or {}
        if row.get('type') == 'stream_event' and delta.get('type') == 'text_delta':
            text = (tail + delta['text']).replace(key, '[redacted]')
            size = min(len(text), len(key) - 1)
            while size and not text.endswith(key[:size]):
                size -= 1
            tail = text[len(text) - size:]
            delta['text'] = text[:len(text) - size]
            pending = row if tail else None
            if not delta['text']:
                continue
        elif pending:
            pending['event']['delta']['text'] = tail
            yield json.dumps(pending).replace(key, '[redacted]').encode() + b'\n'
            pending, tail = None, ''
        yield json.dumps(row).replace(key, '[redacted]').encode() + b'\n'


def run_profile(cmd, env):
    key = values['OPENAI_API_KEY']
    if len(key) < 16:
        return subprocess.call(cmd, env=env, stderr=subprocess.DEVNULL, close_fds=True)
    with subprocess.Popen(cmd, env=env, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                          close_fds=True) as child:
        try:
            lines = iter(lambda: child.stdout.readline(262145), b'')
            for line in redact_frames(lines, key):
                sys.stdout.buffer.write(line)
                sys.stdout.buffer.flush()
            return child.wait()
        finally:
            if child.poll() is None:
                child.kill()


def kilo_catalog():
    # ACP only reports value and name. Fetch the public flags without credentials,
    # proxies or redirects. Only the host sees this file outside the sandbox.
    import http.client
    peer = http.client.HTTPSConnection('ai-gateway.kilo.ai', timeout=8)
    try:
        peer.request('GET', '/api/v1/models')
        response = peer.getresponse()
        limit = 2 * 1024 * 1024
        data = response.read(limit + 1)
        if response.status != 200 or len(data) > limit:
            return []
        rows = json.loads(data)['data']
        free = {}
        for row in rows:
            key = row['id']
            if isinstance(key, str) and len(key) <= 59:
                free[key] = free.get(key, True) and row.get('isFree') is True
        return ['kilo/' + key for key, allowed in free.items() if allowed]
    except (OSError, http.client.HTTPException, ValueError, TypeError, KeyError):
        return []
    finally:
        peer.close()


def command(confined, probe):
    if not confined:
        sys.exit(2)
    args = sys.argv[1:]
    binary = '/bin/' + ENGINE
    env = dict(HOME='/home/test', PATH='/bin', TMPDIR='/tmp', PWD=str(work), LANG='C.UTF-8')
    for key in ('HTTPS_PROXY', 'HTTP_PROXY', 'https_proxy', 'http_proxy'):
        env[key] = proxy
    env['NO_PROXY'] = '127.0.0.1,localhost'
    rules = root / 'rules'
    if ENGINE == 'commandcode':
        if not probe and args[-1:] != ['acp']:
            sys.exit(2)
        env['NODE_USE_ENV_PROXY'] = '1'
        args = ['/bin/pkg/dist/index.mjs', *(['--version'] if probe else args)]
    elif ENGINE == 'antigravity':
        if not probe and args != ['acp']:
            sys.exit(2)
        args = ['--version'] if probe else [
            'acp', '--process-per-session', '--disable-telemetry',
            '--include-default-customizations=false',
        ]
    elif ENGINE == 'kilo':
        if not probe and args != ['acp']:
            sys.exit(2)
        if not probe:
            (root / 'kilo-free.json').write_text(json.dumps(kilo_catalog()))
        added = rules / 'config.json'
        env['KILO_CONFIG_CONTENT'] = json.dumps((json.loads(added.read_text()) if added.exists() else {}) | {
            'permission': {'*': 'deny', 'tyller_*': 'allow'},
            'enabled_providers': ['kilo'],
        })
        args = ['--version'] if probe else ['acp', '--pure']
    elif ENGINE == 'openclaude':
        if not probe and (args[:2] != ['-p', '--disable-slash-commands'] or '--continue' in args):
            sys.exit(2)
        env.update(NODE_USE_ENV_PROXY='1', DISABLE_AUTOUPDATER='1',
                   DISABLE_ERROR_REPORTING='1', OPENCLAUDE_DISABLE_NONESSENTIAL_TRAFFIC='1')
        if not probe and route.exists():
            if args[2:4] != ['--provider', 'anthropic']:
                sys.exit(2)
            env['NO_PROXY'] = '127.0.0.1' if base.scheme == 'http' else ''
            args[2:4] = ['--provider', 'openai', '--provider-env-file', '/etc/provider.env']
        args = ['/bin/pkg/dist/cli.mjs', *(['--version'] if probe else args)]
    else:
        sys.exit(2)

    cmd = ['/usr/bin/bwrap', '--unshare-all', '--unshare-user', '--unshare-pid',
           '--unshare-net', '--new-session', '--cap-drop', 'ALL', '--die-with-parent',
           '--clearenv', '--dir', '/etc', '--dir', '/home/test', '--dev', '/dev',
           '--tmpfs', '/tmp', '--chdir', str(work), '--symlink', 'usr/lib', 'lib',
           '--symlink', 'usr/lib64', 'lib64']
    for name, value in env.items():
        cmd.extend(['--setenv', name, value])
    for path in ('/usr/lib', '/usr/lib64', '/etc/ssl/certs', str(work)):
        cmd.extend(['--ro-bind', path, path])
    for src, dest in ((root / 'guard', '/guard'), (root / 'guard', '/bin/tyller-bridge'),
                      (BINARY, binary), (provider, '/private'),
                      (root / 'bridge', '/bridge'), (root / 'transport', '/transport')):
        cmd.extend(['--ro-bind', str(src), dest])
    if rules.is_dir():  # The guard lets the engine read /etc, not a new root folder.
        cmd.extend(['--ro-bind', str(rules), '/etc/tyller'])
    if ENGINE == 'kilo':
        cmd.extend(['--proc', '/proc', '--remount-ro', '/proc'])
    if ENGINE == 'antigravity':
        # Go's os.Executable needs only this link to re-exec the private ACP worker.
        cmd.extend(['--symlink', binary, '/proc/self/exe'])
        config = root / 'settings.json'
        config.write_text(json.dumps({'permissions': {
            'deny': [f'{action}(*)' for action in (
                'command', 'unsandboxed', 'read_file', 'write_file', 'read_url', 'execute_url')],
            'allow': ['mcp(tyller/*)'],
        }}))
        cmd.extend(['--ro-bind', str(config), '/home/test/.gemini/antigravity-cli/settings.json'])
        if LOGIN.endswith('-unified'):
            # The CLI uses the presence of a marker to select its unified slot.
            marker = root / 'unified'
            marker.touch()
            cmd.extend(['--ro-bind', str(marker), '/home/test/' + LOGIN + '-session'])
    if ENGINE == 'commandcode':
        config = root / 'settings.json'
        # Image vision is a separate billable call. Keep the opt-in off in
        # user config as well as denying the tool in permission settings.
        user = root / 'config.json'
        user.write_text(json.dumps({'imageVisionEnabled': False, 'tasteLearning': False}))
        cmd.extend(['--ro-bind', str(user), '/home/test/.commandcode/config.json'])
        if not probe:
            (root / 'commandcode-images.json').write_text(json.dumps(commandcode_inputs(PACKAGE)))
        config.write_text(json.dumps({'tasteLearning': False, 'permissions': {
            'defaultMode': 'dont-ask',
            'allow': ['mcp__tyller__*'],
            'deny': [
                'Shell', 'PowerShell', 'Read', 'Edit', 'Write', 'WebFetch', 'WebSearch',
                'Agent', 'run_command', 'shell_*', 'monitor_*', 'task_*', 'agent_*',
                'activate_skill', 'ask_user_question', 'get_diagnostics', 'vision',
                'artifact_*', 'canvas_*', 'cron_*', 'schedule_wakeup', 'todo_write',
                'plan_review', 'enter_plan_mode', 'exit_plan_mode', 'taste', '*_taste_file',
            ],
        }}))
        cmd.extend(['--ro-bind', str(config), '/home/test/.commandcode/settings.json'])
    if ENGINE == 'openclaude' and not probe and route.exists():
        cmd.extend(['--ro-bind', str(route), '/etc/provider.env'])
    if PACKAGE:
        cmd.extend(['--ro-bind', PACKAGE, '/bin/pkg'])
    if LOGIN and not probe:
        source = pathlib.Path(PROFILE) / LOGIN
        if source.resolve(strict=True) != source or not source.is_file():
            sys.exit(2)
        cmd.extend(['--ro-bind', str(source), '/home/test/' + LOGIN])
    return [*cmd, '--', '/guard', str(work), binary, *args], {}
