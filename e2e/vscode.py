#!/usr/bin/env python3
"""VS Code with Remote - SSH opens a folder of a new machine and runs a task in its terminal, for each system.

    python3 e2e/vscode.py build/vm.exe [SYSTEM...]        about 4 minutes for each system, two at a time

Runs in WSL and needs VS Code on Windows. Settings, extensions, machines and images are in %TEMP%\\vm-vscode, and the
windows are on a desktop that nobody sees, so your own VS Code is left alone. The pictures of the windows stay in
%TEMP%\\vm-vscode\\shots; delete the folder when you are done. Without a SYSTEM it takes all of them.
"""
import json
import os
import shutil
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor

import watch

SOURCE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WIN_TEMP, LOCAL = subprocess.run(["/mnt/c/Windows/System32/cmd.exe", "/c", "echo %TEMP%& echo %LOCALAPPDATA%"], capture_output=True,
                                 text=True, cwd="/mnt/c", stdin=subprocess.DEVNULL).stdout.split()
WINDOWS_HOME = f"{WIN_TEMP}\\vm-vscode"
HOME = subprocess.run(["wslpath", WINDOWS_HOME], capture_output=True, text=True, check=True).stdout.strip()
ENV = os.environ | {"USERPROFILE": HOME, "WSLENV": "USERPROFILE/p"}
QEMU = open(f"{SOURCE}/qemu.sha256").read().split()[1]
VSCODE = f"{LOCAL}\\Programs\\Microsoft VS Code"
USER = "tester"
SYSTEMS = sys.argv[2:] or ["ubuntu", "ubuntu26", "debian", "fedora", "arch", "alpine", "rocky", "alma", "opensuse"]
T0 = time.time()
failed = []
one_vscode = threading.Lock()


def vm(*args, stdin=b"", timeout=600):
    r = subprocess.run([f"{HOME}/vm.exe", *args], input=stdin, capture_output=True, env=ENV, cwd="/mnt/c", timeout=timeout)
    return r.returncode, r.stdout.decode(errors="replace").strip(), r.stderr.decode(errors="replace").strip()


def check(what, ok, detail=""):
    print(f"{'ok  ' if ok else 'FAIL'} {time.time() - T0:5.0f}s  {what}" + ("" if ok else f"\n     {detail}"), flush=True)
    if not ok:
        failed.append(what)


def prepare():
    os.makedirs(f"{HOME}/user/User", exist_ok=True)
    subprocess.run(["mise", "exec", "--", "go", "build", "-o", f"{HOME}/hidden.exe", "./e2e/hidden"], cwd=SOURCE, check=True,
                   env=os.environ | {"GOOS": "windows", "GOARCH": "amd64", "CGO_ENABLED": "0"})
    shutil.copy(sys.argv[1], f"{HOME}/vm.exe")
    shutil.copy(f"{SOURCE}/build/{QEMU}", HOME)
    vm("update", "off")
    if os.path.exists(f"{HOME}/handles.log"):
        os.remove(f"{HOME}/handles.log")
    with open(f"{HOME}/user/User/settings.json", "w") as f:
        json.dump({
            "remote.SSH.configFile": f"{WINDOWS_HOME}\\.ssh\\config",
            "remote.SSH.remotePlatform": {f"vm-{name}": "linux" for name in SYSTEMS},
            "remote.SSH.showLoginTerminal": False,
            "remote.SSH.useLocalServer": False,
            "security.workspace.trust.enabled": False,
            "task.allowAutomaticTasks": "on",
            "telemetry.telemetryLevel": "off",
            "update.mode": "none",
            "extensions.autoUpdate": "off",
            "window.restoreWindows": "none",
            "workbench.welcomePage.experimentalOnboarding": False,
            "workbench.startupEditor": "none",
        }, f)
    if not os.path.exists(f"{HOME}/extensions/extensions.json"):
        with open(f"{HOME}/install.cmd", "w") as f:
            f.write(f'@call "{VSCODE}\\bin\\code.cmd" --user-data-dir "%~dp0user" --extensions-dir "%~dp0extensions" --install-extension ms-vscode-remote.remote-ssh\r\n')
        subprocess.run(["/mnt/c/Windows/System32/cmd.exe", "/c", "install.cmd"], cwd=HOME, stdin=subprocess.DEVNULL, check=True, timeout=180)


def system(name):
    def sh(script):
        return vm("shell", name, script)[1]

    t = time.time()
    code, _, err = vm("new", name, "--os", name, "--user", USER, timeout=1800)
    check(f"{name}: a new machine ({time.time() - t:.0f} s)", code == 0, err)
    if code:
        return
    try:
        task = {"label": "proof", "type": "shell", "runOptions": {"runOn": "folderOpen"},
                "command": "cmd.exe /c echo from windows > windows; echo $(uname -n) $PWD $TERM_PROGRAM > proof; sleep 600"}
        vm("shell", name, "mkdir -p ~/project/.vscode && cat >~/project/.vscode/tasks.json", stdin=json.dumps({"version": "2.0.0", "tasks": [task]}).encode())
        with one_vscode:
            vscode(name, sh)
    finally:
        code, _, err = vm("rm", name, "--yes")
        check(f"{name}: deleted", code == 0, err)


def vscode(name, sh):
    shots, t = f"{HOME}/shots/{name}", time.time()
    shutil.rmtree(shots, ignore_errors=True)
    os.makedirs(shots)
    window = subprocess.Popen([f"{HOME}/hidden.exe", f"{WINDOWS_HOME}\\shots\\{name}", "400", f"{VSCODE}\\Code.exe", "--user-data-dir", f"{WINDOWS_HOME}\\user",
                               "--extensions-dir", f"{WINDOWS_HOME}\\extensions", "--disable-gpu", "--new-window",
                               "--folder-uri", f"vscode-remote://ssh-remote+vm-{name}/home/{USER}/project"],
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, cwd=HOME)
    proof = ""
    while not proof and time.time() - t < 300 and window.poll() is None:
        time.sleep(3)
        proof = sh("cat ~/project/proof 2>/dev/null")
    seconds = time.time() - t
    time.sleep(8)  # for the picture
    open(f"{shots}/stop", "w").close()
    titles = window.communicate(timeout=60)[0].decode(errors="replace")
    check(f"{name}: VS Code opens the folder and runs a task in its terminal ({seconds:.0f} s)", proof == f"{name} /home/{USER}/project vscode",
          (proof, titles, sh("ls -A ~/.vscode-server; tail -n 20 ~/.vscode-server/.cli.*.log")))
    check(f"{name}: a Windows program from there", sh("cat ~/project/windows").strip() == "from windows", sh("cat ~/project/windows"))


prepare()
watcher = watch.start(f"{HOME}/handles.log")
with ThreadPoolExecutor(2) as pool:
    for done in [pool.submit(system, name) for name in SYSTEMS]:
        done.result()
watch.stop(watcher)
found = watch.jumps(f"{HOME}/handles.log")
check("QEMU's handles did not jump", not found, "\n     ".join(found))
print(f"{len(failed)} failed: {failed}" if failed else "all passed")
sys.exit(bool(failed))
