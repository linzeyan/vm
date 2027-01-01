#!/usr/bin/env python3
"""Measures what vm.exe's machines are like to work in. Runs in WSL or in a machine, on a Windows with nothing else to do.

Usage: e2e/speed.py build/vm.exe systems [SYSTEM...]   CPU, kernel and disk of every system, one machine at a time
       e2e/speed.py build/vm.exe docker [SYSTEM...]    Docker on them: start, build, and files in a container
       e2e/speed.py build/vm.exe kubernetes            what k3s costs: in one machine, then in a cluster of three with 1 CPU and 3 GB
ROUNDS=3 is how often each system has its turn: in between, the others have theirs, so that a slow moment of Windows does not hit
only one of them. A round is about a minute and a half for a system, twice that for docker; a new machine comes on top, the first time.
Everything goes to %TEMP%\\vm-speed, not to your own machines. Each result is a line in results.jsonl there.
The machines are deleted at the end, the images stay. QEMU is the zip next to vm.exe.
"""
import collections
import json
import os
import shutil
import statistics
import subprocess
import sys
import time

import isolated
import watch

SYSTEMS = ["ubuntu", "ubuntu26", "debian", "fedora", "arch", "alpine", "rocky", "alma", "opensuse"]
WIN_TEMP = subprocess.run(["/mnt/c/Windows/System32/cmd.exe", "/c", "echo %TEMP%"], capture_output=True, text=True,
                          cwd="/mnt/c", stdin=subprocess.DEVNULL).stdout.strip()
HOME = subprocess.run(["wslpath", WIN_TEMP], capture_output=True, text=True, check=True).stdout.strip() + "/vm-speed"
ENV = isolated.environment(HOME, f"{WIN_TEMP}\\vm-speed")
EXE = f"{HOME}/vm-speed.exe"
SOURCE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
ROUNDS = int(os.environ.get("ROUNDS", 3))
LESS_IS_BETTER = (" ns", " us", " ms", " s", " MB", "% of one")
results = collections.defaultdict(lambda: collections.defaultdict(list))


def vm(*args, stdin=b"", timeout=1800):
    r = subprocess.run([EXE, *args], input=stdin, env=ENV, capture_output=True, timeout=timeout)
    if r.returncode:
        raise SystemExit(f"vm {' '.join(args)}: {r.stderr.decode(errors='replace')[-800:]}")
    return r.stdout.decode().strip()


def machines():
    return {m["name"]: m["cluster"] for m in json.loads(vm("--json", "ls"))}


def keep(name, found):
    for what, value in found.items():
        results[what][name].append(value)
    with open(f"{HOME}/results.jsonl", "a") as f:
        f.write(json.dumps({"time": time.strftime("%Y-%m-%dT%H:%M:%S"), "name": name, **found}, ensure_ascii=False) + "\n")
    print(f"{time.time() - T0:5.0f}s  {name}: " + ", ".join(f"{k} {v:.4g}" for k, v in found.items()), flush=True)


def timed(*args):
    t = time.time()
    vm(*args)
    return time.time() - t


def measure(name, *args):
    return json.loads(vm("run", name, f"sudo /usr/local/bin/vm-speed {' '.join(args)}"))


def new(name, *args):
    if name not in machines():
        keep(name, {"new s": timed("new", name, *args)})
    vm("run", name, "cat >/tmp/speed && sudo install -m 755 /tmp/speed /usr/local/bin/vm-speed && rm /tmp/speed", stdin=open(f"{HOME}/speed", "rb").read())


def systems(names, docker=False):
    for name in names:
        new(name, "--os", name)
        if docker:
            keep(name, {"docker on s": timed("docker", name, "on")})
        vm("stop", name)
    for _ in range(ROUNDS):
        for name in names:
            found = {"start s": timed("start", name)}
            found |= measure(name, "usage", "20")
            found |= measure(name, "docker" if docker else "system")
            found["stop s"] = timed("stop", name)
            keep(name, found)


def kubernetes():
    new("one", "--cpu", "2", "--mem", "4G")
    vm("docker", "one", "on")
    keep("one, only Docker", measure("one", "usage", "60"))
    keep("one", {"kubernetes on s": timed("kubernetes", "one", "on")})
    time.sleep(120)
    keep("one", measure("one", "usage", "60"))
    vm("rm", "one", "--yes")
    keep("lot", {"cluster new s": timed("cluster", "lot", "new")})
    for name in ("lot-1", "lot-2", "lot-3"):
        new(name)
    keep("lot", {"10 pods s": timed("run", "lot-1", "kubectl create deployment ten --image=busybox --replicas=10 -- sleep 1000000 && kubectl rollout status deployment ten --timeout=600s")})
    time.sleep(120)
    for name in ("lot-1", "lot-2", "lot-3"):
        keep(name, measure(name, "usage", "60"))
    keep("lot", {"cluster stop s": timed("cluster", "lot", "stop")})
    t = time.time()
    vm("cluster", "lot", "start")
    vm("run", "lot-1", "kubectl wait --for=condition=Ready node --all --timeout=600s && kubectl rollout status deployment ten --timeout=600s")
    keep("lot", {"cluster start until all pods run s": time.time() - t})


def table():
    names = list(dict.fromkeys(name for by in results.values() for name in by))
    print("\n| |" + "|".join(names) + "|\n|" + "---|" * (len(names) + 1))
    for what, by in results.items():
        middle = {name: statistics.median(values) for name, values in by.items()}
        best = (min if what.split(",")[0].endswith(LESS_IS_BETTER) else max)(middle.values())
        cells = (f"{middle[n]:.4g}" if n in middle else "" for n in names)
        print(f"|{what}|" + "|".join(f"**{c}**" if c and float(c) == float(f"{best:.4g}") and len(middle) > 1 else c for c in cells) + "|")


if sys.argv[2:3] not in (["systems"], ["docker"], ["kubernetes"]) or set(sys.argv[3:]) - set(SYSTEMS):
    sys.exit(__doc__)
T0 = time.time()
what, names = sys.argv[2], sys.argv[3:] or SYSTEMS
os.makedirs(HOME, exist_ok=True)
shutil.copy(sys.argv[1], EXE)
qemu = open(f"{SOURCE}/qemu.sha256").read().split()[1]
shutil.copy(f"{os.path.dirname(os.path.abspath(sys.argv[1]))}/{qemu}", HOME)
mise = shutil.which("mise") or os.path.expanduser("~/.local/bin/mise")
subprocess.run([mise, "exec", "--", "go", "build", "-trimpath", "-ldflags=-s -w", "-o", f"{HOME}/speed", "./e2e/speed"], cwd=SOURCE, check=True,
               env=os.environ | {"GOOS": "linux", "GOARCH": "amd64", "CGO_ENABLED": "0"})
vm("update", "off")
HANDLES = f"{HOME}/handles.log"
if os.path.exists(HANDLES):
    os.remove(HANDLES)
watcher = watch.start(HANDLES)
try:
    if what == "kubernetes":
        kubernetes()
    else:
        systems(names, docker=what == "docker")
finally:
    table()
    for cluster in set(machines().values()) - {""}:
        vm("cluster", cluster, "rm", "--yes")
    for m in machines():
        vm("rm", m, "--yes")
    watch.stop(watcher)
if jumps := watch.jumps(HANDLES):
    sys.exit("QEMU's handles jumped:\n" + "\n".join(jumps))
