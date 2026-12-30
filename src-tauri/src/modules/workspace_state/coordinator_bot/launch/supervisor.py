# Invoked as an isolated Python program. The Rust host prepends constants for
# the pinned executable, profile directory, provider, selected launch mode and
# the sandbox of this engine (sandbox.rs). Nothing here depends on its name.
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
# The host names the rules by their place in the sandbox.
rules = root / 'rules'
sandbox = json.loads(SANDBOX)
login = sandbox['login']
proxy = 'http://127.0.0.1:39964'
endpoints = {endpoint.encode() for endpoint in sandbox['endpoints']}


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
    [(place, words)] = sandbox['args'].items()
    given = {'exactly': args, 'start': args[:len(words)], 'end': args[-len(words):]}[place]
    if given != words or any(word in args for word in sandbox['refused']):
        sys.exit(2)
    return args + sandbox['added'].split()


def settings(text, over_rules):
    # The host's part may add an agent, never loosen what the sandbox sets.
    added = rules / 'config.json'
    base = json.loads(added.read_text()) if over_rules and added.exists() else {}
    return json.dumps(base | json.loads(text))


def settings_files():
    for file in sandbox['files']:
        path = root / file['name']
        path.write_text(settings(file['json'], file['over_rules']))
        yield from ('--ro-bind', str(path), file['path'])


def command(confined, probe):
    if not confined and not sandbox['bare']:
        sys.exit(2)
    env = {'LANG': 'C.UTF-8'}
    env.update(sandbox['env'])
    args = ['--version'] if probe else arguments()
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
    # A Bun runtime or its standalone child never sees the host's procfs.
    cmd.extend(['--proc', '/proc', '--remount-ro', '/proc'] if sandbox['private_proc']
               else ['--ro-bind', '/proc', '/proc'])
    for path in ('/usr/lib', '/usr/lib64', '/usr/bin/bwrap', '/etc/ssl/certs', str(work)):
        cmd.extend(['--ro-bind', path, '/bin/bwrap' if path == '/usr/bin/bwrap' else path])
    for src, dest in ((root / 'guard', '/guard'), (root / 'guard', '/bin/tyller-bridge'),
                      (BINARY, '/bin/' + ENGINE), (PROFILE if login else provider, '/private'),
                      (root / 'bridge', '/bridge'), (root / 'transport', '/transport')):
        cmd.extend(['--ro-bind', str(src), dest])
    if rules.is_dir():  # The guard lets the engine read /etc, not a new root folder.
        cmd.extend(['--ro-bind', str(rules), '/etc/tyller'])
    if sandbox['helper']:
        name = sandbox['helper']['name']
        cmd.extend(['--ro-bind', str(pathlib.Path(BINARY).with_name(name)), '/bin/' + name])
    cmd.extend(settings_files())
    if login:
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
        for confined in ((True, False) if sandbox['bare'] else (True,)):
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
    if sandbox['route'] and (root / 'provider.env').exists():
        return run_profile(cmd, env)
    return subprocess.call(cmd, env=env, stderr=subprocess.DEVNULL, close_fds=True)


sys.excepthook = lambda *_: None
threading.excepthook = lambda *_: None
sys.exit(main())
