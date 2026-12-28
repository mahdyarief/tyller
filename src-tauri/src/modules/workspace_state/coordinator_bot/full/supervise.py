# Linux subreaper. A CLI can detach a command from its process group.
import ctypes, os, signal, socket, subprocess, sys, threading, time

libc = ctypes.CDLL(None)
stopping = False

def stop(*_):
    global stopping
    stopping = True

def transfer(src, dst):
    while chunk := os.read(src, 65536):
        while chunk:
            chunk = chunk[os.write(dst, chunk):]

def serve(listener):
    with listener.accept()[0] as peer:
        threading.Thread(target=transfer, args=(3, peer.fileno()), daemon=True).start()
        transfer(peer.fileno(), 4)

def drain():
    while True:
        try:
            if os.waitpid(-1, os.WNOHANG)[0]:
                continue
        except ChildProcessError:
            return
        # Children remain ours until reaped. On death their descendants
        # become direct children, including double-forked session leaders.
        with open('/proc/thread-self/children') as children:
            for pid in children.read().split():
                try:
                    os.kill(int(pid), signal.SIGKILL)
                except ProcessLookupError:
                    pass
        time.sleep(.005)

signal.signal(signal.SIGTERM, stop)
if libc.prctl(36, 1, 0, 0, 0) or libc.prctl(1, signal.SIGTERM, 0, 0, 0):
    sys.exit(1)
if os.getppid() != int(sys.argv[1]):
    sys.exit(1)
if sys.argv[2]:
    listener = socket.socket(socket.AF_UNIX)
    listener.bind(sys.argv[2])
    listener.listen(1)
    threading.Thread(target=serve, args=(listener,), daemon=True).start()
try:
    child = subprocess.Popen(sys.argv[3:])
    while not stopping and child.poll() is None:
        time.sleep(.025)
finally:
    drain()
