# Runs a staged supervisor once per case and prints what it would have done.
import http.client
import itertools
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile

script, home, stage = sys.argv[1:]
# Its last lines silence errors and start it.
source = pathlib.Path(script).read_text().rsplit('sys.excepthook', 1)[0]
ARGS = [
    [], ['acp'], ['acp', 'more'], ['--mod', '/etc/tyller/rules.mjs', 'acp'], ['--continue', 'acp'],
    ['app-server', '--stdio'], ['app-server', '--stdio', 'more'],
    ['-p', '--disable-slash-commands'], ['-p', 'other', '--provider', 'anthropic'],
    ['-p', '--disable-slash-commands', '--provider', 'anthropic', '--rules', '/etc/tyller/rules.md'],
    ['-p', '--disable-slash-commands', '--provider', 'anthropic', '--continue'],
]
ROUTES = {None: None, 'https': 'https://example.org:8443/v1', 'http': 'http://127.0.0.1:8123/v1',
          'planted': 'https://other.example/v1'}


class Catalogue:
    status = 200

    def __init__(self, host, **options):
        events.append(['connect', host, options])

    def request(self, *request):
        events.append(['request', *request])

    def getresponse(self):
        return self

    def read(self, limit):
        return json.dumps({'data': [dict(id='a/free', isFree=True), dict(id='b/paid')]}).encode()

    def close(self):
        pass


http.client.HTTPSConnection = Catalogue


def case(mode, args, rules, route, guard):
    global events
    events = []
    with tempfile.TemporaryDirectory() as folder:
        root = pathlib.Path(folder).resolve()
        (root / 'work').mkdir()
        if guard:
            (root / 'guard').write_text('')
        if rules:
            (root / 'rules').mkdir()
            (root / 'rules/rules.md').write_text('rules')
        if rules == 'config':
            (root / 'rules/config.json').write_text(
                '{"agent": 1, "agents": 2, "permission": {"*": "allow"}, "permissions": [], "policies": []}')
        if ROUTES[route]:
            url = ROUTES[route]
            (root / 'provider.env').write_text(f'OPENAI_BASE_URL={url}\nOPENAI_API_KEY=fixture-secret-1234\n')
            port = 8443 if route != 'http' else 8123
            host = '127.0.0.1' if route == 'http' else 'example.org'
            (root / 'endpoint').write_text(json.dumps([url.split(':')[0], host, port]))
        os.chdir(root / 'work')
        sys.argv = ['supervisor', *args]

        def run(kind):
            def start(cmd, env=None, **options):
                events.append([kind, cmd, env])
                if kind == 'run':  # Fails the probe, so that every mode is tried.
                    return subprocess.CompletedProcess(cmd, 1, b'')
                return 0
            return start

        names = {'__file__': str(root / 'supervisor'), '__name__': 'supervisor'}
        header, rest = source.split('\n# Invoked', 1)
        real = subprocess.run, subprocess.call
        try:
            exec(header + f'\nMODE = {mode!r}\n# Invoked' + rest, names)
            names['listen'] = lambda name, handler: events.append(
                ['listen', name, handler.__name__, 'connect_private' in handler.__code__.co_names])
            if 'run_profile' in names:
                names['run_profile'] = run('redacted')
            subprocess.run, subprocess.call = run('run'), run('call')
            end = names['main']()
        except SystemExit as stop:
            end = stop.code  # Main returns the same status.
        finally:
            subprocess.run, subprocess.call = real
        files = {}
        for path in sorted(root.rglob('*')):
            name = str(path.relative_to(root))
            if path.is_symlink():
                files[name] = 'link to ' + os.readlink(path)
            elif path.is_file():
                files[name] = path.read_text()
        os.chdir('/')
        text = json.dumps(dict(
            case=[mode, args, rules, route, guard], end=end, events=events, files=files,
            endpoints=sorted(e.decode() for e in names.get('endpoints', ()))))
        for value, name in ((str(root), '<root>'), (stage, '<stage>'), (home, '<home>')):
            text = text.replace(value, name)
        return json.loads(re.sub(r'/[^" ]*/tyller-openclaude-[^/]+/pkg', '<package>', text))


def cases(mode, args):
    return [case(mode, *rest) for rest in itertools.product(
        args, (None, 'plain', 'config'), ROUTES, (True, False))]


json.dump(dict(probe=cases('probe', [[]]), confined=cases('confined', ARGS), cli=cases('cli', ARGS)),
          sys.stdout)
