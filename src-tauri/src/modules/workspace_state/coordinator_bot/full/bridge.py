#!/usr/bin/python3 -I
import os, socket, threading

def transfer(src, dst):
    while chunk := os.read(src, 65536):
        while chunk:
            chunk = chunk[os.write(dst, chunk):]

with socket.socket(socket.AF_UNIX) as peer:
    peer.connect(os.path.join(os.path.dirname(__file__), 'pipe'))
    threading.Thread(target=transfer, args=(0, peer.fileno()), daemon=True).start()
    transfer(peer.fileno(), 1)
