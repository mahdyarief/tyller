#!/usr/bin/python3 -I
# CLI-only fallback. No inherited bridge descriptors or reusable secrets.
import os
import pathlib
import socket
import threading

sock = socket.socket(socket.AF_UNIX)
sock.connect(str(pathlib.Path(__file__).parent / 'bridge'))


def upload():
    while data := os.read(0, 16384):
        sock.sendall(data)
    sock.shutdown(socket.SHUT_WR)


threading.Thread(target=upload, daemon=True).start()
while data := sock.recv(16384):
    while data:
        data = data[os.write(1, data):]
