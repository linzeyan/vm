#!/usr/bin/env python3
"""Watches the handles of every QEMU while vm.exe is tested, and tells what they are when they jump.

Usage: e2e/watch.py LOG COMMAND...    runs the command, fails if it fails or if there was a jump
       e2e/watch.py LOG               goes on until it is stopped
The tests in this folder and VDITerm's `make drive WHAT=machines` do it by themselves. Runs in WSL or in a machine.
"""
import hashlib
import os
import shutil
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))


def program():
    temp = subprocess.run(["/mnt/c/Windows/System32/cmd.exe", "/c", "echo %TEMP%"], capture_output=True, text=True, cwd="/mnt/c", stdin=subprocess.DEVNULL).stdout.strip()
    folder = subprocess.run(["wslpath", temp], capture_output=True, text=True, check=True).stdout.strip() + "/vm-watch"
    exe = f"{folder}/handles-{hashlib.sha256(open(f'{HERE}/handles/main.go', 'rb').read()).hexdigest()[:8]}.exe"
    if not os.path.exists(exe):
        os.makedirs(folder, exist_ok=True)
        mise = shutil.which("mise") or os.path.expanduser("~/.local/bin/mise")
        subprocess.run([mise, "exec", "--", "go", "build", "-o", exe, "./e2e/handles"], cwd=os.path.dirname(HERE), check=True,
                       env=os.environ | {"GOOS": "windows", "GOARCH": "amd64", "CGO_ENABLED": "0"})
    return exe


def start(log):
    """Watches until stop() or until this program ends."""
    before = os.path.getsize(log) if os.path.exists(log) else 0
    with open(log, "ab") as out:
        watcher = subprocess.Popen([program()], stdin=subprocess.PIPE, stdout=out, stderr=out, cwd="/mnt/c")
    for _ in range(150):
        if os.path.getsize(log) > before:
            return watcher
        time.sleep(0.2)
    watcher.kill()
    raise RuntimeError("the watcher of the handles does not start")


def stop(watcher):
    watcher.stdin.close()
    watcher.wait(timeout=30)


def jumps(log):
    return [line.strip() for line in open(log, errors="replace") if " JUMP: " in line]


if __name__ == "__main__":
    log, command = sys.argv[1], sys.argv[2:]
    if not command:
        sys.exit(start(log).wait())
    if os.path.exists(log):
        os.remove(log)
    watcher = start(log)
    code = subprocess.run(command).returncode
    stop(watcher)
    print(*jumps(log), sep="\n")
    sys.exit(code or bool(jumps(log)))
