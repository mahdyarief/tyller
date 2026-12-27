# Shares the fixed relay, CONNECT filter and process lifetime with supervisor.py.
# Only Rust-generated mount names are accepted. Never import a shell environment.
endpoints = {
    'antigravity': {b'daily-cloudcode-pa.googleapis.com:443', b'oauth2.googleapis.com:443'},
    'commandcode': {b'api.commandcode.ai:443'},
    'kilo': {b'ai-gateway.kilo.ai:443'},
    'openclaude': {b'api.anthropic.com:443', b'platform.claude.com:443', b'claude.ai:443'},
}[ENGINE]


def command(confined, probe):
    if not confined:
        sys.exit(2)
    args = sys.argv[1:]
    binary = '/bin/' + ENGINE
    env = dict(HOME='/home/test', PATH='/bin', TMPDIR='/tmp', PWD=str(work), LANG='C.UTF-8')
    for key in ('HTTPS_PROXY', 'HTTP_PROXY', 'https_proxy', 'http_proxy'):
        env[key] = proxy
    env['NO_PROXY'] = '127.0.0.1,localhost'
    if ENGINE == 'commandcode':
        if not probe and args != ['acp']:
            sys.exit(2)
        env['NODE_USE_ENV_PROXY'] = '1'
        args = ['/bin/pkg/dist/index.mjs', '--version' if probe else 'acp']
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
        env['KILO_CONFIG_CONTENT'] = json.dumps({
            'permission': {'*': 'deny', 'tyller_*': 'allow'},
            'enabled_providers': ['kilo'],
        })
        args = ['--version'] if probe else ['acp', '--pure']
    elif ENGINE == 'openclaude':
        if not probe and (args[:2] != ['-p', '--disable-slash-commands'] or '--continue' in args):
            sys.exit(2)
        env.update(NODE_USE_ENV_PROXY='1', DISABLE_AUTOUPDATER='1',
                   DISABLE_ERROR_REPORTING='1', OPENCLAUDE_DISABLE_NONESSENTIAL_TRAFFIC='1')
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
    if PACKAGE:
        cmd.extend(['--ro-bind', PACKAGE, '/bin/pkg'])
    if LOGIN and not probe:
        source = pathlib.Path(PROFILE) / LOGIN
        if source.resolve(strict=True) != source or not source.is_file():
            sys.exit(2)
        cmd.extend(['--ro-bind', str(source), '/home/test/' + LOGIN])
    return [*cmd, '--', '/guard', str(work), binary, *args], {}
