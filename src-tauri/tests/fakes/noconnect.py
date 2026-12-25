#!/usr/bin/env python3
# noconnect.py: fails connect() with EPERM for the command it runs, like the
# network restriction of Codex's sandbox. Same mechanism: a seccomp BPF filter
# installed with PR_SET_SECCOMP before exec. Linux only.
import ctypes
import os
import sys

# BPF opcodes
BPF_LD, BPF_W, BPF_ABS = 0x00, 0x00, 0x20
BPF_JMP, BPF_JEQ, BPF_K = 0x05, 0x10, 0x00
BPF_RET = 0x06
SECCOMP_RET_ALLOW = 0x7FFF0000
SECCOMP_RET_ERRNO = 0x00050000 | 1  # EPERM
PR_SET_NO_NEW_PRIVS = 38
PR_SET_SECCOMP = 22
SECCOMP_MODE_FILTER = 2


class SockFilter(ctypes.Structure):
    _fields_ = [("code", ctypes.c_ushort), ("jt", ctypes.c_ubyte), ("jf", ctypes.c_ubyte), ("k", ctypes.c_uint32)]


class SockFprog(ctypes.Structure):
    _fields_ = [("len", ctypes.c_ushort), ("filter", ctypes.POINTER(SockFilter))]


def install():
    machine = os.uname().machine
    if machine in ("x86_64", "AMD64"):
        arch, sys_connect, sys_prctl = 0xC000003E, 42, 157
    elif machine in ("aarch64", "arm64"):
        arch, sys_connect, sys_prctl = 0xC00000B7, 203, 167
    else:
        return "no filter on this architecture"
    # seccomp_data: nr at offset 0, arch at offset 4
    insns = [
        (BPF_LD | BPF_W | BPF_ABS, 0, 0, 4),                    # load arch
        (BPF_JMP | BPF_JEQ | BPF_K, 0, 4, arch),                # match -> next, else allow
        (BPF_LD | BPF_W | BPF_ABS, 0, 0, 0),                    # load nr
        (BPF_JMP | BPF_JEQ | BPF_K, 0, 1, sys_connect),         # connect -> errno, else allow
        (BPF_RET | BPF_K, 0, 0, SECCOMP_RET_ERRNO),
        (BPF_RET | BPF_K, 0, 0, SECCOMP_RET_ALLOW),
        (BPF_RET | BPF_K, 0, 0, SECCOMP_RET_ALLOW),
    ]
    array = (SockFilter * len(insns))(*[SockFilter(*row) for row in insns])
    program = SockFprog(len(insns), array)
    libc = ctypes.CDLL(None, use_errno=True)
    prctl = libc.prctl
    prctl.restype = ctypes.c_int
    if prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), "prctl(PR_SET_NO_NEW_PRIVS)")
    if prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, ctypes.byref(program), 0, 0) != 0:
        raise OSError(ctypes.get_errno(), "prctl(PR_SET_SECCOMP)")
    return "connect() is refused with EPERM"


def main():
    if len(sys.argv) < 2:
        sys.stderr.write("usage: noconnect.py <command> [args...]\n")
        return 2
    note = install()
    os.execvp(sys.argv[1], sys.argv[1:])
    return 127


if __name__ == "__main__":
    sys.exit(main())
