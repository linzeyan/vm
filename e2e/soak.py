#!/usr/bin/env python3
"""Uses one real machine a little for days, and writes down what it saw.

Usage: vm.exe new soak --init soak-init.sh   once
       e2e/soak.py                           one round; the systemd user timer vm-soak starts it every 15 minutes
       e2e/soak.py report                    what happened so far
Every round is a line in vm-soak/rounds.jsonl at the top of the repository. After a problem the machine's logs are
copied next to it. The unit vm-soak-watch writes the handles of QEMU to vm-soak/handles.log.
Rounds only happen while WSL is on, the machine itself does not need WSL.
"""

import base64
import datetime
import glob
import hashlib
import json
import os
import shutil
import subprocess
import sys
import time

VM = "soak"
DAILY_RESTART = "12:30"


def guest(stamp, big):
    """Runs in the machine. Everything it reports as written must still be there in the next round."""
    os.chdir(os.path.expanduser("~/soak"))

    def sh(command):
        return subprocess.run(command, shell=True, capture_output=True, text=True, timeout=120).stdout.strip()

    def write(path, data):
        with open(path + ".new", "wb") as f:
            f.write(data)
            f.flush()
            os.fsync(f.fileno())
        os.rename(path + ".new", path)

    def sql(query):
        for _ in range(60):
            if out := sh(f'sudo docker exec pg psql -U postgres -Atc "{query}"'):
                return out
            time.sleep(1)
        return ""

    out = {"time": time.time(), "uptime": float(open("/proc/uptime").read().split()[0])}
    os.makedirs("data", exist_ok=True)
    sums = json.load(open("sums.json")) if os.path.exists("sums.json") else {}
    out["damaged"] = [n for n, s in sums.items() if hashlib.sha256(open(f"data/{n}", "rb").read()).hexdigest() != s]
    journal = open("journal").read().split("\n")[:-1] if os.path.exists("journal") else []
    out["journal"] = journal[-1] if journal else ""

    out["balanced"] = sql("select (select sum(abalance) from pgbench_accounts) = (select sum(bbalance) from pgbench_branches)"
                          " and (select sum(abalance) from pgbench_accounts) = (select sum(tbalance) from pgbench_tellers)")
    if big:
        out["tps"] = sh("sudo docker exec pg pgbench -n -U postgres -c 4 -T 20 postgres 2>/dev/null | awk '/^tps/{print $3}'")
        t = time.time()
        sh("head -c 600000000 /dev/urandom > big && sync big && rm big")
        out["big_seconds"] = round(time.time() - t, 1)
    out["history"] = int(sql("select count(*) from pgbench_history") or -1)

    # A new name for every version: after a power cut either the old or the new list is there, and its files are whole.
    keep = list(sums)[20 if len(sums) >= 200 else 0:]
    new = {f"{stamp}-{i}": os.urandom(100_000) for i in range(20)}
    for n, data in new.items():
        write(f"data/{n}", data)
    write("sums.json", json.dumps({n: sums[n] for n in keep} | {n: hashlib.sha256(d).hexdigest() for n, d in new.items()}).encode())
    for n in set(os.listdir("data")) - set(keep) - set(new):
        os.remove(f"data/{n}")
    with open("journal", "a") as f:
        f.write(stamp + "\n")
        f.flush()
        os.fsync(f.fileno())

    out["kernel"] = sorted(set(sh("sudo dmesg -t --level=emerg,alert,crit,err").split("\n")) - {""})
    out["failed_units"] = sh("systemctl --failed --plain --no-legend | awk '{print $1}'")
    out["disk_used_mb"] = int(sh("df -m --output=used / | tail -1"))
    out["memory"] = sh("free -m | awk '/Mem:/{print \"used\", $3, \"cache\", $6}'")
    out["network"] = any(sh("timeout 20 bash -c '</dev/tcp/archive.ubuntu.com/80' && echo yes") == "yes" for _ in range(3))
    out["windows_program"] = "Microsoft Windows" in sh("cmd.exe /c ver")
    shared = "/mnt/c/Users/Public/vm-soak.bin"
    data = os.urandom(5_000_000)
    try:
        with open(shared, "wb") as f:
            f.write(data)
        out["mnt_c"] = open(shared, "rb").read() == data
        os.remove(shared)
    except OSError as e:
        out["mnt_c"] = str(e)
    print(json.dumps(out))


# Asks Windows about the processes of the machine, and uses the drive and a port the way a Windows program does.
WINDOWS = r"""
[Console]::OutputEncoding = [Text.Encoding]::UTF8
$ProgressPreference = 'SilentlyContinue'
function last($what) { try { (& $what | Out-String).Trim().Split("`n")[-1].Trim() } catch { "$_" } }
function sizes($p) { if ($p) { @{ memory_mb = [int]($p.WorkingSetSize / 1MB); private_mb = [int]($p.PrivatePageCount / 1KB / 1KB); handles = $p.HandleCount; threads = $p.ThreadCount; cpu_s = [int](($p.KernelModeTime + $p.UserModeTime) / 1e7) } } }
$o = Get-CimInstance Win32_OperatingSystem
$all = Get-CimInstance Win32_Process -Filter "Name='qemu-system-x86_64.exe' or Name='vm.exe'"
[ordered]@{
  up_since = ([DateTimeOffset]$o.LastBootUpTime).ToUnixTimeSeconds()
  free_mb = [int]($o.FreePhysicalMemory / 1024)
  qemu = sizes ($all | ? CommandLine -match '-name "?NAME"? ' | Select -First 1)
  helper = sizes ($all | ? CommandLine -match 'helper "?NAME"?' | Select -First 1)
  drive = last { Get-Content DRIVE\home\dev\soak\journal -Tail 1 -ErrorAction Stop }
  saved = last { Set-Content DRIVE\home\dev\soak\from-windows STAMP -ErrorAction Stop; 'yes' }
  port = last { [Text.Encoding]::UTF8.GetString((Invoke-WebRequest -UseBasicParsing -TimeoutSec 20 http://localhost:18080/journal).RawContentStream.ToArray()) }
  network = last { (New-Object Net.Sockets.TcpClient).ConnectAsync('archive.ubuntu.com', 80).Wait(20000) }
  time = ([DateTimeOffset]::Now).ToUnixTimeMilliseconds() / 1000
} | ConvertTo-Json -Compress
"""

TOP = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(sys.argv[0]))))
LOG = f"{TOP}/vm-soak"
EXE = f"/mnt/c/Users/{os.environ.get('USER', '')}/Downloads/vm/vm.exe"
MACHINE = f"/mnt/c/Users/{os.environ.get('USER', '')}/.local/share/vm/machines/{VM}"


def vm(*args, stdin=b"", timeout=300):
    r = subprocess.run([EXE, *args], input=stdin, capture_output=True, timeout=timeout, cwd="/mnt/c")
    return r.returncode, r.stdout.decode().strip(), r.stderr.decode().strip()


def windows(stamp, drive):
    script = WINDOWS.replace("NAME", VM).replace("DRIVE", drive).replace("STAMP", stamp)
    r = subprocess.run(["/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-EncodedCommand", base64.b64encode(script.encode("utf-16-le")).decode()],
                       stdin=subprocess.DEVNULL, capture_output=True, timeout=120, cwd="/mnt/c")
    return json.loads(r.stdout.decode().strip().split("\n")[-1])


def rounds():
    if not os.path.exists(f"{LOG}/rounds.jsonl"):
        return []
    return [json.loads(line) for line in open(f"{LOG}/rounds.jsonl")]


def watch_handles(problems, known):
    if subprocess.run(["systemctl", "--user", "is-active", "-q", "vm-soak-watch"]).returncode:
        subprocess.run(["systemd-run", "--user", "-q", "--collect", "--unit=vm-soak-watch", sys.executable, f"{os.path.dirname(os.path.abspath(__file__))}/watch.py", f"{LOG}/handles.log"], check=True)
    if os.path.exists(f"{LOG}/handles.log") and os.path.exists(f"{MACHINE}/pid"):
        qemu = open(f"{MACHINE}/pid").read().strip()
        problems += [line for line in open(f"{LOG}/handles.log").read().split("\n") if f" JUMP: QEMU {qemu} " in line and line not in known]


def one_round():
    before = rounds()
    last = next((r for r in reversed(before) if r.get("windows")), None)
    now = datetime.datetime.now()
    stamp = now.strftime("%Y-%m-%dT%H:%M:%S")
    problems = []
    r = {"stamp": stamp, "problems": problems}

    def state():
        code, out, err = vm("--json", "ls")
        if code:
            raise RuntimeError(f"vm ls failed with {code}: {err or out}")
        return next((m for m in json.loads(out) if m["name"] == VM), None)

    def timed(*args):
        t = time.time()
        code, _, err = vm(*args)
        r[args[0]] = {"seconds": round(time.time() - t, 1), "says": err}
        if code:
            problems.append(f"vm {args[0]} failed: {err}")

    try:
        watch_handles(problems, {p for b in before for p in b["problems"]})
        machine = state()
        if not machine:
            raise RuntimeError("there is no machine called " + VM)
        known = {line for b in before for line in b.get("pauses", [])}
        r["pauses"] = [line for line in open(f"{MACHINE}/helper.log").read().split("\n") if "stood still" in line and line not in known]
        problems += r["pauses"]
        if machine["state"] == "running":
            r["idle_mb"] = windows(stamp, machine["drive"])["qemu"]["memory_mb"]
        if machine["state"] != "running":
            up_since = windows(stamp, "V:")["up_since"]
            r["was_off"] = "Windows restarted" if not last or up_since > last["windows"]["time"] else "Windows did not restart"
            if r["was_off"] != "Windows restarted":
                problems.append(f"the machine was {machine['state']}, but Windows did not restart")
            timed("start", VM)
        elif now.strftime("%H:%M") >= DAILY_RESTART and not any("stop" in b and b["stamp"][:10] == stamp[:10] for b in before):
            timed("stop", VM)
            timed("start", VM)

        big = not any(b["stamp"][:13] == stamp[:13] and b.get("guest", {}).get("tps") for b in before)
        code, out, err = vm("shell", VM, "python3", "-", "guest", stamp, "big" if big else "small", stdin=open(__file__, "rb").read())
        if code:
            raise RuntimeError(f"the round in the machine failed: {err[-600:]}")
        r["guest"] = g = json.loads(out)
        if last:
            for what, ok in [("the last line of the journal is lost", g["journal"] >= last["stamp"]),
                             ("PostgreSQL lost transactions", g["history"] >= last["guest"]["history"])]:
                if not ok:
                    problems.append(what)
        known = {line for b in before for line in b.get("guest", {}).get("kernel", [])}
        if before and (new := [line for line in g["kernel"] if line not in known]):
            problems.append(f"new kernel errors: {new}")
        for what, ok in [("damaged files: " + ", ".join(g["damaged"]), not g["damaged"]), ("PostgreSQL does not add up", g["balanced"] == "t"),
                         ("failed units: " + g["failed_units"], not g["failed_units"]),
                         ("cmd.exe does not run", g["windows_program"]), (f"/mnt/c: {g['mnt_c']}", g["mnt_c"] is True)]:
            if not ok:
                problems.append(what)

        time.sleep(2)
        r["windows"] = w = windows(stamp, state()["drive"])
        clock = float(vm("shell", VM, "date +%s.%N")[1]) - w["time"]
        r["disk_mb"] = os.path.getsize(f"{MACHINE}/disk.qcow2") >> 20
        r["clock_off_s"] = round(clock, 1)
        for what, ok in [(f"the drive shows {w['drive']}", w["drive"] == stamp), (f"saving on the drive: {w['saved']}", w["saved"] == "yes"),
                         (f"the port answers {w['port']}", w["port"] == stamp), (f"the clock is off by {clock:.1f} s", abs(clock) < 10),
                         ("what Windows saved did not arrive", vm("shell", VM, "cat ~/soak/from-windows")[1] == stamp),
                         ("no network, but Windows has it", g["network"] or w["network"] != "True"),
                         ("the helper is gone", w["helper"]), ("QEMU is gone", w["qemu"]),
                         ("nobody watches the handles of QEMU", f" QEMU {open(f'{MACHINE}/pid').read().strip()} " in open(f"{LOG}/handles.log").read())]:
            if not ok:
                problems.append(what)
        r["seconds"] = round(time.time() - now.timestamp())
    except Exception as e:
        problems.append(f"{type(e).__name__}: {e}")

    os.makedirs(LOG, exist_ok=True)
    with open(f"{LOG}/rounds.jsonl", "a") as f:
        f.write(json.dumps(r, ensure_ascii=False) + "\n")
    if problems:
        os.makedirs(f"{LOG}/{stamp}", exist_ok=True)
        for path in glob.glob(f"{MACHINE}/*.log"):
            shutil.copy(path, f"{LOG}/{stamp}/")
    print(json.dumps(r, ensure_ascii=False, indent=1))


def report():
    all = rounds()
    good = [r for r in all if r.get("windows")]
    if not good:
        return print("no complete round yet")
    print(f"{len(all)} rounds from {all[0]['stamp']} to {all[-1]['stamp']}, {sum(bool(r['problems']) for r in all)} with problems")
    for r in all:
        for p in r["problems"]:
            print(f"  {r['stamp']}  {p}")
        if r.get("guest", {}).get("network") is False and r.get("windows", {}).get("network", "True") != "True":
            print(f"  {r['stamp']}  no network, in Windows neither")
    for r in all:
        if "was_off" in r or "stop" in r:
            print(f"  {r['stamp']}  {r.get('was_off', 'daily stop and start')}: " + ", ".join(f"{k} {r[k]['seconds']} s" for k in ("stop", "start") if k in r))
    print(f"{'':22}{'first':>9}{'smallest':>9}{'biggest':>9}{'last':>9}")
    for name, value in [("disk file MB", lambda r: r["disk_mb"]), ("used by Linux MB", lambda r: r["guest"]["disk_used_mb"]),
                        ("QEMU idle MB", lambda r: r["idle_mb"]), ("QEMU after use MB", lambda r: r["windows"]["qemu"]["memory_mb"]), ("QEMU handles", lambda r: r["windows"]["qemu"]["handles"]),
                        ("helper memory MB", lambda r: r["windows"]["helper"]["memory_mb"]), ("helper handles", lambda r: r["windows"]["helper"]["handles"]),
                        ("Windows free MB", lambda r: r["windows"]["free_mb"]), ("clock off s", lambda r: r["clock_off_s"]),
                        ("pgbench tps", lambda r: float(r["guest"]["tps"])), ("600 MB write s", lambda r: r["guest"]["big_seconds"])]:
        seen = []
        for r in good:
            try:
                seen.append(value(r))
            except (KeyError, TypeError, ValueError):
                pass
        if seen:
            print(f"{name:22}{seen[0]:>9.0f}{min(seen):>9.0f}{max(seen):>9.0f}{seen[-1]:>9.0f}")


if sys.argv[1:2] == ["guest"]:
    guest(sys.argv[2], sys.argv[3] == "big")
elif sys.argv[1:2] == ["report"]:
    report()
else:
    one_round()
