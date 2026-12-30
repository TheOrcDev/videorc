#!/usr/bin/env python3
"""Starts a program and lets one of its threads stand still for a moment.

The Hide screen check loses the graphics chip on purpose with it: the engine's
drawing thread stops answering, exactly when the check wants it, in any engine
and without a build of its own. The program runs as a child, because Linux lets
a parent hold its own child's threads and nobody else's.

  linux-pause-thread.py <program> [args...]

Commands come on file descriptor 3, one a line, and are answered there:

  pause <thread name> <ms>   ->  paused <epoch ms>  then  resumed <epoch ms>
                             or  failed <why>
"""

import ctypes
import os
import signal
import subprocess
import sys
import threading
import time

PTRACE_DETACH = 17
PTRACE_SEIZE = 0x4206
PTRACE_INTERRUPT = 0x4207
WALL = 0x40000000
PR_SET_PDEATHSIG = 1

libc = ctypes.CDLL(None, use_errno=True)
libc.ptrace.argtypes = [ctypes.c_long, ctypes.c_long, ctypes.c_void_p, ctypes.c_void_p]
libc.ptrace.restype = ctypes.c_long


def ptrace(request, tid):
    if libc.ptrace(request, tid, None, None) != 0:
        code = ctypes.get_errno()
        raise OSError(code, os.strerror(code))


def threads_named(pid, name):
    """The kernel keeps 15 letters of a thread's name."""
    found = []
    for tid in os.listdir(f"/proc/{pid}/task"):
        try:
            with open(f"/proc/{pid}/task/{tid}/comm", encoding="utf8") as comm:
                if comm.read().strip() == name[:15]:
                    found.append(int(tid))
        except OSError:
            pass  # It ended just now.
    return found


def pause(pid, name, ms, say):
    found = threads_named(pid, name)
    if len(found) != 1:
        say(f"failed {len(found)} threads are called {name}")
        return
    tid = found[0]
    ptrace(PTRACE_SEIZE, tid)
    try:
        ptrace(PTRACE_INTERRUPT, tid)
        os.waitpid(tid, WALL)
        say(f"paused {time.time() * 1000:.0f}")
        time.sleep(ms / 1000)
    finally:
        ptrace(PTRACE_DETACH, tid)
    say(f"resumed {time.time() * 1000:.0f}")


def main():
    control = os.fdopen(3, "r", encoding="utf8", closefd=False)

    def say(text):
        os.write(3, f"{text}\n".encode())

    # The program never outlives this one, whatever happens to it.
    child = subprocess.Popen(
        sys.argv[1:], preexec_fn=lambda: libc.prctl(PR_SET_PDEATHSIG, signal.SIGKILL, 0, 0, 0)
    )
    signal.signal(signal.SIGTERM, lambda *_: child.send_signal(signal.SIGTERM))

    def ended():
        # Leaves the threads to the pause: only the program itself is waited for.
        while os.path.exists(f"/proc/{child.pid}") and child.poll() is None:
            time.sleep(0.05)
        os._exit(child.returncode if (child.returncode or 0) >= 0 else 128 - child.returncode)

    threading.Thread(target=ended, daemon=True).start()
    for line in control:
        command, name, ms = line.split()
        try:
            if command != "pause":
                raise ValueError(f"unknown command {command}")
            pause(child.pid, name, float(ms), say)
        except (OSError, ValueError) as error:
            say(f"failed {error}")
    child.wait()


if __name__ == "__main__":
    main()
