#!/usr/bin/env python3
"""Drives the real vm.exe from WSL or from a machine: creates a machine, uses it, deletes it.

Usage: e2e/e2e.py build/vm.exe           everything, on a new machine that is deleted at the end
       e2e/e2e.py build/vm.exe drive_c   only these functions, on a machine that is kept for the next time
       e2e/e2e.py build/vm.exe debian    a new machine with this system instead, which is deleted at the end
Everything goes to %TEMP%\\vm-e2e, not to your own machines. The images stay there for the next run.
Needs about 5 GB of free Windows memory. Your own machines can stay on. QEMU is the zip next to vm.exe.
"""

import fcntl
import glob
import hashlib
import http.server
import json
import os
import pty
import re
import select
import shutil
import struct
import subprocess
import sys
import termios
import threading
import time
import zipfile

import isolated
import watch

WIN_TEMP = subprocess.run(["/mnt/c/Windows/System32/cmd.exe", "/c", "echo %TEMP%"], capture_output=True, text=True,
                          cwd="/mnt/c", stdin=subprocess.DEVNULL).stdout.strip()
TEMP = subprocess.run(["wslpath", WIN_TEMP], capture_output=True, text=True, check=True).stdout.strip()
HOME = f"{TEMP}/vm-e2e"
EXE = f"{HOME}/vm-e2e.exe"  # a name of its own, so that tasks() does not find the machines you are using
VM = "e2e"
USER = "tester"
DATA = f"{HOME}/.local/share/vm"
WINDOWS_HOME = f"{WIN_TEMP}\\vm-e2e"
ENV = isolated.environment(HOME, WINDOWS_HOME)
LINUX_HOME = "/mnt/c" + WINDOWS_HOME[2:].replace("\\", "/")
SOURCE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
QEMU = open(f"{SOURCE}/qemu.sha256").read().split()[1]
HANDLES = f"{HOME}/handles.log"
V = "V:"  # the drive of the machine, another letter if one of yours is on
failed = []
provoked = []


NOT_STARTED = "UtilAcceptVsock"  # WSL says this when it had no memory in one piece to start a Windows program with.


def run(command, **options):
    for _ in range(3):
        r = subprocess.run(command, capture_output=True, **options if "input" in options else {"stdin": subprocess.DEVNULL} | options)
        if NOT_STARTED not in str(r.stderr):
            break
        print(f"     WSL did not start {command[:3]}, once more", flush=True)
    return r


def at_once(count, *args):
    """Runs the same vm command several times together. Returns the exit code, stdout and stderr of each one that WSL started."""
    many = [subprocess.Popen([EXE, *args], env=ENV, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.PIPE) for _ in range(count)]
    seen = [[b.decode() for b in p.communicate(timeout=240)] for p in many]
    return [(p.returncode, out, err) for p, (out, err) in zip(many, seen) if NOT_STARTED not in err]


def vm(*args, stdin=b"", timeout=240):
    r = run([EXE, *args], input=stdin, env=ENV, timeout=timeout)
    return r.returncode, r.stdout.decode().replace("\r\n", "\n").strip(), r.stderr.decode().strip()


def notices(*args, stdin=b"", timeout=240):
    """What a program gets from vm --json: the exit code, stdout and the notices."""
    code, out, err = vm("--json", *args, stdin=stdin, timeout=timeout)
    return code, out, [json.loads(line) for line in err.splitlines()]


def check(what, ok, detail=""):
    print(f"{'ok  ' if ok else 'FAIL'} {time.time() - T0:5.0f}s  {what}" + ("" if ok else f"\n     {detail}"), flush=True)
    if not ok:
        failed.append(what)


class Terminal:
    """vm.exe in a real terminal."""

    def __init__(self, *args, rows=40, cols=100):
        self.text = self.seen = self.raw = ""
        self.pid, self.fd = pty.fork()
        if self.pid == 0:
            fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
            os.execvpe(EXE, [EXE, *args], ENV)

    def resize(self, rows, cols):
        fcntl.ioctl(self.fd, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))

    def send(self, keys):
        os.write(self.fd, keys.encode())

    def expect(self, pattern, timeout=15):
        end = time.time() + timeout
        while time.time() < end:
            plain = re.sub(r"\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b\[[0-9;?]*[A-Za-z]", "", self.text)
            if m := re.search(pattern, plain):
                self.raw, self.text = self.text, ""
                return m
            if select.select([self.fd], [], [], 0.2)[0]:
                try:
                    new = os.read(self.fd, 65536).decode(errors="replace")
                except OSError:
                    break
                if "\x1b[6n" in new:  # Windows asks where the cursor is, and waits for the answer
                    self.send("\x1b[1;1R")
                self.text += new
        self.seen = plain
        return None

    def code(self):
        for _ in range(50):
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                return os.waitstatus_to_exitcode(status)
            time.sleep(0.2)
        os.kill(self.pid, 9)
        return None


def tasks(name):
    out = run(["/mnt/c/Windows/System32/tasklist.exe", "/FI", f"IMAGENAME eq {name}", "/FO", "CSV", "/NH"]).stdout.decode(errors="replace")
    return re.findall(rf'"{name}","(\d+)"', out)


def qemus():
    return len(tasks("qemu-system-x86_64.exe"))


def kill(pid):
    run(["/mnt/c/Windows/System32/taskkill.exe", "/F", "/PID", pid])


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", newline="") as f:
        f.write(text)


def read(path):
    try:
        with open(path) as f:
            return f.read()
    except OSError as e:
        return str(e)


# git compares sizes: when they lag behind the writes, a fresh clone looks modified.
SIZE = """
import os, sys
wrong = 0
for i in range(200):
    with open(sys.argv[1], "wb", buffering=0) as f:
        f.write(b"x" * 100_000)
        wrong += os.fstat(f.fileno()).st_size != 100_000
os.remove(sys.argv[1])
print(wrong, "wrong")
"""

# Reads without pause; a text without its end was read with the size it had before the edit.
FRESH = """
import sys, time
cut, seen, end = 0, set(), time.time() + 4.5
while time.time() < end:
    s = open(sys.argv[1]).read()
    if s:
        seen.add(s)
        cut += not s.endswith("END\\n")
print(len(seen), "versions,", cut, "cut off")
"""


def drive_c():
    c = LINUX_HOME + "/shared"
    os.makedirs(f"{HOME}/shared", exist_ok=True)
    write(f"{HOME}/shared/中文 檔案.txt", "from windows")
    check("C: is readable at /mnt/c", vm("shell", VM, f"cat '{c}/中文 檔案.txt'")[1] == "from windows", vm("shell", VM, "mount | tail -1; ls /mnt/c"))
    check("C: is writable", vm("shell", VM, f"echo from linux > {c}/new.txt")[0] == 0 and read(f"{HOME}/shared/new.txt") == "from linux\n")
    check("root sees C: too", vm("shell", VM, f"sudo cat {c}/new.txt")[1] == "from linux")
    check("programs on C: can be run", vm("shell", VM, f"printf '#!/bin/sh\necho ran' > {c}/x.sh; test -x {c}/x.sh && {c}/x.sh")[1] == "ran")
    script = f"cd {c} && head -c 60000000 /dev/urandom > big && sha256sum < big && sync && mv big big2 && mkdir -p a/b && rm -r a && ls"
    code, out, err = vm("shell", VM, script)
    here = subprocess.run(["sha256sum"], stdin=open(f"{HOME}/shared/big2", "rb"), capture_output=True, text=True).stdout
    check("a 60 MB file arrives whole; rename, mkdir, rm", code == 0 and out.startswith(here.strip()) and "a\n" not in out, (code, out, err))
    write(f"{HOME}/shared/size.py", SIZE)
    check("a file has its full size while it is being written", vm("shell", VM, f"python3 {c}/size.py {c}/size.tmp")[1] == "0 wrong", vm("shell", VM, f"python3 {c}/size.py {c}/size.tmp"))
    write(f"{HOME}/shared/fresh.py", FRESH)
    write(f"{HOME}/shared/edit.txt", "0 END\n")
    reader = subprocess.Popen([EXE, "shell", VM, f"python3 {c}/fresh.py {c}/edit.txt"], env=ENV, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    time.sleep(1.5)
    for i in range(1, 6):
        write(f"{HOME}/shared/edit.txt", "x" * i * 50 + "END\n")
        time.sleep(0.4)
    out = reader.communicate(timeout=30)[0].decode().strip()
    check("edits made on Windows are seen at once and whole", out == "6 versions, 0 cut off", out)
    code, out, err = vm("shell", VM, "ls /mnt/c/Windows/System32/config/SAM; cat '/mnt/c/System Volume Information'")
    check("what Windows denies stays denied", code != 0 and "root" not in out, (code, out, err))


FRESH_V = r"""$d = 'V:\home\tester\v'
$first = "$([IO.File]::ReadAllText("$d\edit").Trim()) $((Get-Item "$d\edit").Length)"
New-Item "$d\go" | Out-Null
$t = Get-Date
while (((Get-Date) - $t).TotalSeconds -lt 20) {
  $size = (Get-Item "$d\edit").Length; $text = [IO.File]::ReadAllText("$d\edit").Trim()
  if ($text -ne 'old' -and $size -gt 4) { "$first, then $text $size"; exit }
  Start-Sleep -Milliseconds 200
}
"$first, no change seen: $text $size"
"""


def powershell(script):
    path = f"{HOME}/shared/script.ps1"
    with open(path, "w", encoding="utf-8-sig") as f:
        f.write("[Console]::OutputEncoding = [Text.Encoding]::UTF8\n" + script.replace("V:", V))
    r = run(["/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", f"{WINDOWS_HOME}\\shared\\script.ps1"], timeout=90)
    return (r.stdout + r.stderr).decode(errors="replace").replace("\r\n", "\n").strip()


def find_drive(name=VM):
    global V
    for _ in range(20):
        if letter := next(m["drive"] for m in json.loads(notices("ls")[1]) if m["name"] == name):
            V = letter
            return
        time.sleep(0.5)
    raise SystemExit("the machine has no drive, and V: may be another machine")


def drive_names():
    """What Explorer calls the network drives, and what it keeps about the ones of this machine."""
    return powershell(r"""(New-Object -ComObject Shell.Application).NameSpace(17).Items() | % Name
(Get-ChildItem HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\MountPoints2).PSChildName | ? { $_ -match '^##127.*#NAME$' }""".replace("NAME", VM)).split("\n")


# Prints what Explorer is told about folders of the drive, for some seconds.
LISTEN = r"""Add-Type -ReferencedAssemblies System.Windows.Forms -TypeDefinition @'
using System; using System.Runtime.InteropServices; using System.Text; using System.Windows.Forms;
public class Listen : NativeWindow {
  [StructLayout(LayoutKind.Sequential)] struct Entry { public IntPtr pidl; public int recursive; }
  [DllImport("shell32.dll")] static extern uint SHChangeNotifyRegister(IntPtr w, int sources, int events, uint msg, int n, ref Entry e);
  [DllImport("shell32.dll")] static extern IntPtr SHChangeNotification_Lock(IntPtr h, uint pid, out IntPtr pidls, out int ev);
  [DllImport("shell32.dll")] static extern bool SHChangeNotification_Unlock(IntPtr l);
  [DllImport("shell32.dll", CharSet=CharSet.Unicode)] static extern bool SHGetPathFromIDListW(IntPtr p, StringBuilder s);
  public Listen() {
    CreateHandle(new CreateParams());
    var e = new Entry { recursive = 1 };
    SHChangeNotifyRegister(Handle, 0x8003, 0x1000, 0x8001, 1, ref e);
  }
  protected override void WndProc(ref Message m) {
    if (m.Msg == 0x8001) {
      IntPtr pidls; int ev; var l = SHChangeNotification_Lock(m.WParam, (uint)m.LParam.ToInt64(), out pidls, out ev);
      if (l != IntPtr.Zero) {
        var s = new StringBuilder(1000); SHGetPathFromIDListW(Marshal.ReadIntPtr(pidls), s);
        Console.WriteLine(s); SHChangeNotification_Unlock(l);
      }
    }
    base.WndProc(ref m);
  }
}
'@
$l = New-Object Listen
New-Item "V:\home\tester\go" | Out-Null
$end = (Get-Date).AddSeconds(6)
while ((Get-Date) -lt $end) { [System.Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 100 }
(dir V:\home\tester\open).Name -join ','
"""


def drive_v():
    def sh(command):
        return vm("shell", VM, command)

    os.makedirs(f"{HOME}/shared", exist_ok=True)
    find_drive()
    check(f"the machine is drive {V} in Windows", vm("ls")[1].endswith(V) and "home" in powershell("(dir V:\\).Name"), (vm("ls"), powershell("net use")))
    sh("mkdir -p ~/open; touch ~/open/a ~/open/b")
    before, opened = powershell(r"(dir V:\home\tester\open).Name -join ','"), time.time()
    names = drive_names()
    check(f"Explorer calls it {VM} ({V})", f"{VM} ({V})" in names and sum(n.startswith("##") for n in names) <= 2, names)
    sh("rm -rf ~/v; mkdir -p ~/v/many ~/v/tree/a/b; cd ~/v; echo hello > '中文 檔案.txt'; head -c 40000000 /dev/urandom > big; ln -s tree link; ln -s /nowhere broken; "
       "touch 'q?' 'a:b' dot. tree/a/b/f; mkfifo pipe; printf '#!/bin/sh\necho 1\n' > run.sh; chmod +x run.sh; cd many; seq 5000 | xargs touch")
    out = powershell(r"""cd V:\home\tester\v; (dir | sort Name).Name -join ','; Get-Content '中文 檔案.txt'; (dir many).Count; (dir link).Name; (Get-FileHash big).Hash.ToLower()""").split("\n")
    check("a listing has the files that Windows can open, and follows links", out[0] == "big,link,many,run.sh,tree,中文 檔案.txt" and out[3] == "a", out)
    check("content, 5000 files in a folder, 40 MB", out[1:3] == ["hello", "5000"] and out[4] == sh("sha256sum < ~/v/big")[1].split()[0], out)
    out = powershell(r"""cd V:\home\tester\v; $ErrorActionPreference = 'Stop'
Copy-Item big back; Copy-Item C:\Windows\System32\where.exe .; (Get-Item where.exe).LastWriteTime -eq (Get-Item C:\Windows\System32\where.exe).LastWriteTime
[IO.File]::WriteAllText("$PWD\run.sh", "#!/bin/sh`necho 2`n"); ren '中文 檔案.txt' '新.txt'; mkdir new\deep | Out-Null; Set-Content new\deep\y y; rmdir -r tree; del big""")
    check("files copied to it keep their time", out == "True", out)
    code, out, err = sh("cd ~/v; sha256sum < back; ./run.sh; cat 新.txt; cat new/deep/y; ls")
    check("Windows writes, renames, makes and deletes; a script stays executable", out.split("\n")[1:3] == ["2", "hello"] and "tree" not in out and "big" not in out, (out, err))
    check("40 MB from Windows arrive whole", out.split()[0] == sh("sha256sum < ~/v/back")[1].split()[0] and sh("stat -c %s ~/v/back")[1] == "40000000", out)
    for what in [r"Get-Content V:\etc\shadow", r"Set-Content V:\etc\x x", r"Set-Content V:\etc\hosts x", r"mkdir V:\etc\x", r"Remove-Item V:\etc\hostname"]:
        out = powershell(what)
        check(f"what root owns is refused, and Windows says so: {what}", "FullyQualifiedErrorId" in out, out)
    check("a pipe is refused, it does not hold up the drive", "FullyQualifiedErrorId" in powershell(r"Get-Content V:\home\tester\v\pipe") and powershell(r"Get-Content V:\etc\hostname") == VM)
    check("and nothing happened to it", sh("[ ! -e /etc/x ] && [ -s /etc/hosts ] && cat /etc/hostname")[1] == VM)

    sh("echo old > ~/v/edit")
    writer = subprocess.Popen([EXE, "shell", VM, "cd ~/v; until [ -e go ]; do sleep 0.1; done; sleep 1; echo new content > edit"], env=ENV, stdin=subprocess.DEVNULL)
    out = powershell(FRESH_V)
    writer.wait()
    check("an edit in the machine is seen by a program that read the file just before", out == "old 4, then new content 12", out)

    check("Windows programs run in a folder of the machine", sh("cd ~/v; cmd.exe /c cd; cmd.exe /c type 新.txt")[1].split("\n") == [f"{V}\\home\\tester\\v", "hello"], sh("cd ~/v; cmd.exe /c cd"))
    check("and from its disk", "cmd.exe" in sh("cd ~/v; chmod +x where.exe; ./where.exe cmd.exe")[1], sh("cd ~/v; ./where.exe cmd.exe"))
    check("wslpath knows the drive", sh(f"cd ~/v; wslpath -w .; wslpath -u '{V}\\home\\{USER}'")[1] == f"{V}\\home\\{USER}\\v\n/home/{USER}", sh("wslpath -w ~"))
    size = [int(n) for n in powershell("$d = [IO.DriveInfo]'V:'; $d.AvailableFreeSpace; $d.TotalSize").split()]
    df = [int(n) for n in sh("df -B1 --output=avail,size / | tail -1")[1].split()]
    check("the size of the drive is that of the disk in the machine", size[1] == df[1] and abs(size[0] - df[0]) < 100 << 20, (size, df))
    time.sleep(max(0, 80 - time.time() + opened))
    writer = subprocess.Popen([EXE, "shell", VM, "until [ -e go ]; do sleep 0.1; done; cd open; mv a renamed; rm b; touch new"], env=ENV, stdin=subprocess.DEVNULL)
    told = powershell(LISTEN).split("\n")
    writer.wait()
    check("Explorer is told about a change in a folder that was opened more than a minute ago", before == "a,b" and f"{V}\\home\\tester\\open" in told[:-1] and told[-1] == "new,renamed", (before, told))

    port, secret = re.search(V + r" +\\\\127\.0\.0\.1@(\d+)(?:\\DavWWWRoot)?\\(\w+)\\", powershell("net use")).groups()
    curl = run(["/mnt/c/Windows/System32/curl.exe", "-s", "-X", "PROPFIND", "-w", "%{http_code} ", f"http://127.0.0.1:{port}/", f"http://127.0.0.1:{port}/etc/hosts"]).stdout.decode()
    check("without the secret there is only the size of the disk to see", curl.startswith("<?xml") and curl.count("<D:response>") == curl.count("404 page not found") == 1 and secret not in curl, curl)
    for pid in tasks("vm-e2e.exe"):
        kill(pid)
    sh("true")
    time.sleep(3)
    check("the drive comes back when the helper was killed", powershell(r"Get-Content V:\home\tester\v\新.txt") == "hello" and powershell("net use").count(f"\\{VM}") == 1, powershell("net use"))


def windows_programs():
    c = LINUX_HOME + "/shared"
    windows = WINDOWS_HOME + "\\shared"
    find_drive()

    def sh(command, **kw):
        return vm("shell", VM, command, **kw)

    check("cmd.exe runs", "Microsoft Windows" in sh("cmd.exe /c ver")[1], sh("cmd.exe /c ver"))
    check("Chinese output is UTF-8 without a terminal", "找不到" in sh("cmd.exe /c dir nothere 2>&1; powershell.exe -NoProfile -c '\"找不到 $PWD\"'")[1], sh("powershell.exe -NoProfile -c '\"找不到\"'"))
    check("it still runs after apt has updated Python", "Microsoft Windows" in sh("sudo systemctl restart systemd-binfmt; cmd.exe /c ver")[1], sh("ls /proc/sys/fs/binfmt_misc; cmd.exe /c ver"))
    check("root can run it too", "Microsoft Windows" in sh("sudo cmd.exe /c ver")[1])
    check("its exit code comes back", sh("cmd.exe /c exit 9")[0] == 9)
    check("exit code 256 does not become 0", sh("cmd.exe /c exit 256")[0] == 1)
    check("stderr stays apart", sh("cmd.exe /c 'echo oops 1>&2' 2>/dev/null")[1] == "" and "oops" in sh("cmd.exe /c 'echo oops 1>&2'")[2])
    check("stdin reaches it and ends", sh("printf 'b\\r\\na\\r\\n' | /mnt/c/Windows/System32/sort.exe")[1] == "a\nb")
    here = subprocess.run(["sha256sum"], stdin=open(f"{HOME}/shared/big2", "rb"), capture_output=True, text=True).stdout.strip()
    check("60 MB of output arrives whole", sh(f"cat {c}/big2 | sha256sum")[1] == here and sh(f"cmd.exe /c type {c}/big2 | sha256sum")[1] == here)
    check("it starts in the folder you are in", sh(f"cd {c} && cmd.exe /c cd")[1].lower() == windows.lower(), sh(f"cd {c} && cmd.exe /c cd"))
    check("where Windows cannot go it starts where it can do no harm", sh("mkdir -p '/tmp/a:b'; cd '/tmp/a:b'; cmd.exe /c cd")[1].lower() == "c:\\windows", sh("cd '/tmp/a:b'; cmd.exe /c cd"))
    check("a path below /mnt/c becomes a Windows path", sh(f"cmd.exe /c type '{c}/中文 檔案.txt'")[1] == "from windows", sh(f"cmd.exe /c type '{c}/中文 檔案.txt'"))
    out = sh("TEXT='中 文' FOLDER=/mnt/c/Users FOLDERS=/mnt/c/a:/home userprofile=/mnt/c/b WSLENV=TEXT:FOLDER/p:FOLDERS/l:userprofile/p "
             "cmd.exe /c 'echo %TEXT% %FOLDER% %FOLDERS% %USERPROFILE%'")
    check("it gets the variables in WSLENV", out[1] == f"中 文 C:\\Users C:\\a;{V}\\home C:\\b", out)
    check("wslpath", sh(f"wslpath -w {c}; cd {c}; wslpath -w .; wslpath -u '{windows}'; wslpath -m .")[1].split("\n")
          == [windows, windows, c, windows.replace("\\", "/")], sh(f"wslpath -w {c}; wslpath -u '{windows}'"))
    check("timeout ends the program on Windows as well", sh("timeout 2 /mnt/c/Windows/System32/PING.EXE -n 60 127.0.0.1")[0] == 124 and not wait_gone("PING.EXE"))
    fake = "mkdir -p /tmp/fake && printf '#!/bin/sh\\necho \"$@\"' > /tmp/fake/cmd.exe && chmod +x /tmp/fake/cmd.exe && PATH=/tmp/fake:$PATH "
    check("code opens a folder of the machine", sh(fake + "code ~")[1] == f"/c code --remote ssh-remote+vm-{VM} /home/{USER}", sh(fake + "code ~"))
    check("code does not pass on a command hidden in a name", sh("mkdir -p '/tmp/a&b'; " + fake + "code '/tmp/a&b'")[0] == 1)

    t = Terminal("shell", VM)
    t.expect(r"\$ ")
    t.send("echo stays; cmd.exe /c ver\r")
    seen = t.expect(r"stays\s+Microsoft Windows[^\n]*\n[^$]*\$ ")
    check("in a terminal the screen is not cleared", seen and "\x1b[2J" not in t.raw, repr(t.raw[-600:]))
    t.send("TEXT=listed WSLENV=TEXT cmd.exe /c 'echo [%TEXT%]'\r")
    check("variables reach it there too", t.expect(r"\[listed\]\s[^$]*\$ "), repr(t.seen[-600:]))
    t.send("cmd.exe\r")
    check("cmd.exe is interactive", t.expect(V + r"\\home\\tester>"), repr(t.seen[-600:]))
    t.send("echo 中文字\r")
    check("Chinese works in it", t.expect(r"echo 中文字\s+中文字"), repr(t.seen[-600:]))
    t.send("ping -n 60 127.0.0.1\r")
    t.expect(r"127.0.0.1.*\n.*127.0.0.1")
    t.send("\x03")
    check("Ctrl+C stops the program inside of it", t.expect(V + r"\\home\\tester>") and not wait_gone("PING.EXE"), repr(t.seen[-600:]))
    t.resize(30, 91)
    time.sleep(1)
    t.send("mode con\r")
    check("a resize reaches it", t.expect(r"\D91\s"), repr(t.seen[-600:]))
    t.send("exit 3\r")
    t.expect(r"\$ ")
    t.send("echo code=$?; stty -a | head -1; exit\r")
    check("then the shell goes on", t.expect(r"code=3\s+speed \d+ baud; rows 30; columns 91"), repr(t.seen[-600:]))
    t.code()


def held_mb():
    """How much of Windows' memory QEMU holds."""
    pid = read(f"{DATA}/machines/{VM}/pid")
    out = run(["/mnt/c/Windows/System32/tasklist.exe", "/FI", f"PID eq {pid}", "/FO", "CSV", "/NH"]).stdout.decode(errors="replace")
    return int(re.search(r'"([\d,.]+) K"', out)[1].replace(",", "").replace(".", "")) // 1024


def disk_mb():
    return os.path.getsize(f"{DATA}/machines/{VM}/disk.qcow2") >> 20


# Answers with the number of bytes it got, after the other side said it has no more.
COUNT = """
import socket
s = socket.create_server(("0.0.0.0", 18003))
while True:
    c, _ = s.accept()
    n = 0
    while b := c.recv(65536):
        n += len(b)
    c.sendall(b"%d bytes" % n)
    c.close()
"""

COUNTED = """$c = New-Object Net.Sockets.TcpClient; $c.Connect('127.0.0.1', 18003); $s = $c.GetStream()
$s.Write((New-Object byte[] 5000000), 0, 5000000); $c.Client.Shutdown('Send'); (New-Object IO.StreamReader $s).ReadToEnd()"""


def ports():
    def sh(command):
        return vm("shell", VM, command)

    def serve(port, address, text):
        sh(f"mkdir -p ~/www{port}; echo {text} > ~/www{port}/index.html; "
           f"setsid python3 -m http.server {port} --bind {address} --directory ~/www{port} >/dev/null 2>&1 </dev/null &")

    def get(port, path="", host="localhost"):
        return run(["/mnt/c/Windows/System32/curl.exe", "-sS", "--max-time", "20", f"http://{host}:{port}/{path}"]).stdout

    def wait(port, text, host="localhost"):
        """How long it takes until the port answers with text."""
        t = time.time()
        while time.time() - t < 6:
            if get(port, host=host).strip() == text:
                return time.time() - t
            time.sleep(0.2)
        return None

    sh("pkill -f http.server; true")
    serve(18000, "127.0.0.1", "local")
    t = wait(18000, b"local")
    check(f"a program that starts to listen in the machine answers at localhost on Windows ({t} s)", t is not None, vm("port", VM))
    check("at 127.0.0.1 and ::1 too", get(18000, host="127.0.0.1").strip() == b"local" and get(18000, host="[::1]").strip() == b"local")
    sh("head -c 60000000 /dev/urandom > ~/www18000/big")
    t = time.time()
    big = get(18000, "big")
    t = time.time() - t
    check(f"60 MB arrive whole ({60 / t:.0f} MB/s)", sh("sha256sum < ~/www18000/big")[1].split()[0] == hashlib.sha256(big).hexdigest(), len(big))
    many = run(["/mnt/c/Windows/System32/curl.exe", "-sZ", "--parallel-immediate", "http://localhost:18000/?[1-20]"]).stdout
    check("20 connections at once", many.split() == [b"local"] * 20, many)
    serve(18002, "::1", "six")
    check("a program that listens only at ::1", wait(18002, b"six") is not None, vm("port", VM))
    write(f"{HOME}/shared/count.py", COUNT)
    sh(f"setsid python3 {LINUX_HOME}/shared/count.py >/dev/null 2>&1 </dev/null &")
    time.sleep(2)
    out = run(["/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-c", COUNTED], text=True).stdout
    check("the end of the input arrives, the answer comes back", out.strip() == "5000000 bytes", out)

    os.makedirs("/tmp/vm-e2e-www", exist_ok=True)
    write("/tmp/vm-e2e-www/index.html", "windows")
    other = subprocess.Popen([sys.executable, "-m", "http.server", "18001", "--bind", "127.0.0.1", "--directory", "/tmp/vm-e2e-www"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        check("(WSL itself now has port 18001 on Windows)", wait(18001, b"windows", "127.0.0.1") is not None)
        serve(18001, "0.0.0.0", "machine")
        time.sleep(3)
        code, out, err = vm("port", VM)
        check("a port that Windows uses is left alone, and vm port says so", get(18001, host="127.0.0.1") == b"windows" and re.search(rf"localhost:18001 +18001 +in use.*vm port {VM} 28001:18001", out), (out, err))
        code, out, err = vm("port", VM, "28001:18001")
        check("vm port adds another way to it", code == 0 and re.search(r"localhost:28001 +18001$", out, re.M) and get(28001).strip() == b"machine", (code, out, err))
    finally:
        other.terminate()
    check("it is taken when it is free again", wait(18001, b"machine") is not None, vm("port", VM))
    sh("pkill -f 'http.server 18000'")
    time.sleep(2.5)
    check("a port is given back when the program ends", "18000" not in vm("port", VM)[1], vm("port", VM))
    vm("stop", VM)
    code, out, err = vm("port", VM)
    check("nothing is left when the machine is off", get(18001) == b"" and "is off" in err and "localhost:28001" in out and f"\\{VM}" not in powershell("net use"), (out, err, powershell("net use")))
    check("and Explorer has forgotten the drive", not any(VM in n for n in drive_names()), drive_names())
    vm("start", VM)
    serve(18001, "127.0.0.1", "again")
    check("an added port is still there after a restart", wait(28001, b"again") is not None, vm("port", VM))
    code, out, err = vm("port", VM, "28001", "--remove")
    check("and can be removed", code == 0 and "28001" not in out and get(28001) == b"" and get(18001).strip() == b"again", (code, out, err))


def memory():
    vm("shell", VM, "setsid python3 -c 'import os, time; x = os.urandom(300_000_000); time.sleep(300)' >/dev/null 2>&1 </dev/null &")
    vm("shell", VM, "python3 -c 'x = b\"x\" * 1_100_000_000'")
    before, t = held_mb(), time.time()
    while held_mb() > before - 500 and time.time() - t < 240:
        time.sleep(3)
    seconds = time.time() - t
    time.sleep(3)
    now = held_mb()
    check(f"unused memory goes back to Windows ({before} MB to {now} MB after {seconds:.0f} s)", now <= before - 500)
    vm("shell", VM, "python3 -c 'x = b\"x\" * 300_000_000'")
    then = held_mb()
    check(f"but not all of it, and Linux takes what stayed first ({now} MB to {then} MB)", now > 700 and then < now + 150)
    vm("shell", VM, "pkill -f urandom")
    threads = int(powershell(f"(Get-Process -Id {read(f'{DATA}/machines/{VM}/pid')}).Threads.Count"))
    check(f"QEMU keeps the threads for its disk while it is idle ({threads})", threads >= 64)


def out_of_memory():
    """Programs in a small machine want more memory than it has."""
    def sh(command, timeout=240):
        return vm("shell", VM, command, timeout=timeout)

    def works(when):
        """What people need to go on: a shell, C:, Windows programs, ports and the drive."""
        t = time.time()
        same = sh("cat /proc/sys/kernel/random/boot_id")[1] == boot
        seconds = time.time() - t
        check(f"{when}, it is the same Linux and a shell opens ({seconds:.1f} s)", same and seconds < 10, sh("uptime"))
        check(f"{when}, C: and Windows programs work", sh(f"cat {LINUX_HOME}/oom.txt")[1] == "here" and "Microsoft Windows" in sh("cmd.exe /c ver")[1], sh(f"ls {LINUX_HOME}; cmd.exe /c ver"))
        sh("setsid python3 -m http.server 18300 >/dev/null 2>&1 </dev/null & sleep 2")
        web = run(["/mnt/c/Windows/System32/curl.exe", "-sS", "--max-time", "10", "-o", "NUL", "-w", "%{http_code}", "http://localhost:18300/"]).stdout
        sh("pkill -f 'http.server 18300'")
        check(f"{when}, ports work", web == b"200", (web, vm("port", VM)))
        check(f"{when}, the drive works", powershell(rf"Get-Content {V}\etc\hostname") == VM, powershell("net use"))
        lost = sh("systemctl --failed --no-legend --plain; systemctl --user --failed --no-legend --plain")[1]
        check(f"{when}, no service is missing", lost == "", lost)

    write(f"{HOME}/oom.txt", "here")
    vm("stop", VM)
    code, _, err = vm("set", VM, "--mem", "512M")
    t = time.time()
    code, _, err = vm("start", VM)
    check(f"a machine with 512 MB starts ({time.time() - t:.0f} s)", code == 0, err)
    find_drive()
    print("     " + sh("free -m | sed -n 2,3p")[1].replace("\n", "\n     "), flush=True)
    boot = sh("cat /proc/sys/kernel/random/boot_id")[1]

    t = time.time()
    code, out, err = sh("python3 -c 'x = []\nwhile True: x.append(b\"x\" * 10_000_000)'; echo code=$?")
    check(f"a program that never has enough is ended, its shell is not ({time.time() - t:.0f} s)", code == 0 and "code=137" in out, (code, out, err))
    works("after it")
    t = time.time()
    sh("for i in $(seq 40); do python3 -c 'import time; x = b\"x\" * 30_000_000; time.sleep(20)' & done; wait")
    print(f"     40 programs with 30 MB each took {time.time() - t:.0f} s", flush=True)
    works("after 40 programs")
    log = read(f"{DATA}/machines/{VM}/serial.log")
    killed = re.findall(r"Out of memory: Killed process \d+ \((.*?)\)", log)
    check(f"the boot log tells who was ended: {sorted(set(killed))}", killed, log[-1500:])
    print("     " + sh("sudo journalctl -k -b --no-pager | grep -c 'Killed process'")[1] + " in the journal", flush=True)

    vm("stop", VM)
    vm("set", VM, "--mem", "2G")
    vm("start", VM)


def no_space():
    """The disk in the machine is full, or almost. Windows must say so, and keep the file that it could not replace."""
    os.makedirs(f"{HOME}/shared", exist_ok=True)
    find_drive()
    for left in [0, 2_000_000]:
        vm("shell", VM, "mkdir -p ~/full; cd ~/full; rm -f *; echo precious > copied; echo precious > saved; sync; "
           f"fallocate -l $(($(df -B1 --output=avail / | tail -1) - {left})) fill; [ {left} -gt 0 ] || cat /dev/zero > fill2")
        out = powershell(r"""cd V:\home\tester\full; $data = New-Object byte[] 3000000; $file = "$PSScriptRoot\3mb"
[IO.File]::WriteAllBytes($file, $data)
foreach ($name in 'copied', 'new') { try { Copy-Item $file $name -ErrorAction Stop; "$name done" } catch { "$name $_".Trim() } }
foreach ($name in 'saved', 'another') { try { [IO.File]::WriteAllBytes("$PWD\$name", $data); "$name done" } catch { "$name $_".Trim() } }""")
        seen = vm("shell", VM, "cd ~/full; df -B1 --output=avail / | tail -1; rm -f fill*; md5sum *")[1]
        kept = "".join(f"\n{hashlib.md5(b'precious' + bytes([10])).hexdigest()}  {name}" for name in ["copied", "saved"])
        check(f"Windows says that a file does not fit in {left} bytes, and the old one stays", "done" not in out and seen == seen.split("\n")[0] + kept, (out, seen))
    vm("shell", VM, "rm -r ~/full")


def disk_full():
    """Windows refuses writes to the end of the disk file for a while, as when C: is full."""
    size = os.path.getsize(f"{DATA}/machines/{VM}/disk.qcow2")
    script = (f"$f = [IO.File]::Open('{WINDOWS_HOME}\\.local\\share\\vm\\machines\\{VM}\\disk.qcow2', 'Open', 'Read', 'ReadWrite'); "
              f"$f.Lock({size + 30_000_000}, 1000000000000); 'locked'; Start-Sleep 16")
    lock = subprocess.Popen(["/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe", "-NoProfile", "-c", script], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    lock.stdout.readline()
    writer = subprocess.Popen([EXE, "shell", VM, "dd if=/dev/zero of=~/full bs=1M count=600 conv=fsync 2>&1 && echo written"], env=ENV, stdin=subprocess.DEVNULL, stdout=subprocess.PIPE)
    time.sleep(6)
    code, _, err = vm("shell", VM, "true")
    check("a full Windows disk stops the machine, and it says why", "waiting for disk space" in vm("ls")[1] and code == 1 and "make space" in err, (vm("ls"), err))
    lock.wait()
    out = writer.communicate(timeout=60)[0].decode()
    check("it goes on without an error when there is space", "written" in out and "running" in vm("ls")[1] and vm("shell", VM, "rm ~/full; echo fine")[1] == "fine", out)
    log = read(f"{DATA}/machines/{VM}/helper.log")
    check("the log tells how long the machine stood still", "the machine stood still for" in log, log)


def power():
    """Stops, starts and crashes the machine, and changes its size on the way."""
    def size():
        return vm("shell", VM, "echo $(nproc) $(free -m | awk '/Mem:/{print $2}') $(lsblk -bdno SIZE /dev/vda) $(df -B1 --output=size / | tail -1)")[1]

    def is_size(cpus, mb, disk):
        seen = [int(n) for n in size().split()]
        return seen[0] == cpus and 0.88 * mb < seen[1] < mb and seen[2] == disk << 30 and seen[3] > (disk - 1.9) * (1 << 30)

    before = qemus()
    disk = int(re.search(r"of (\d+) GB", vm("ls")[1])[1])
    # Linux tells the disk about deleted files in the background. The 14th number is how many sectors it has told so far.
    waste = """echo kept > ~/kept; dd if=/dev/zero of=~/big bs=1M count=1600 conv=fsync 2>/dev/null
told() { awk '{print $14}' /sys/block/vda/stat; }
before=$(told); rm ~/big; sync
for i in $(seq 60); do [ $(($(told) - before)) -gt 3000000 ] && break; sleep 1; done
sync; echo $i s"""

    seen = at_once(12, "ls")
    check("it is running for everyone who asks at the same time", len(seen) > 5 and all(re.search(rf"{VM} +ubuntu +running", out) for _, out, _ in seen), seen)
    for args, why in [(["--disk", "10G"], "only grow"), (["--cpu", "0"], "CPUs"), (["--mem", "4"], "4G"), (["--mem", "100M"], "at least")]:
        code, _, err = vm("set", VM, *args)
        check(f"set {' '.join(args)} is refused", code == 1 and why in err, (code, err))
    code, out, err = vm("set", VM, "--disk", f"{disk + 1}G")
    check("the disk grows while the machine is on", code == 0 and err == "" and is_size(2, 2048, disk + 1), (code, out, err, size()))
    code, out, err = vm("set", VM, "--cpu", "1", "--mem", "1536M")
    check("set says when CPU and memory change", code == 0 and "vm start" in err and is_size(2, 2048, disk + 1), (code, out, err, size()))

    vm("shell", VM, waste)
    mb, t = disk_mb(), time.time()
    code, _, err = vm("stop", VM)
    check(f"stop ({time.time() - t:.0f} s)", code == 0 and qemus() == before - 1, err)
    check(f"it gives the space of deleted files back ({mb} MB to {disk_mb()} MB)", "giving 1." in err and disk_mb() < mb - 1000, err)
    check("ls shows it stopped", re.search(rf"{VM} +ubuntu +stopped", vm("ls")[1]), vm("ls"))
    check("stop twice is fine", vm("stop", VM)[0] == 0)
    code, _, err = vm("set", VM, "--disk", f"{disk + 2}G")
    check("set works while it is off", code == 0 and err == "", err)

    file = f"{DATA}/machines/{VM}/disk.qcow2"
    os.truncate(file, os.path.getsize(file) + (3 << 29))
    mb = disk_mb()
    t = time.time()
    both = at_once(2, "start", VM)
    check(f"two starts at once give one QEMU ({time.time() - t:.0f} s)", all(code == 0 for code, _, _ in both) and qemus() == before, both)
    check(f"an unused end of the disk file goes back too ({mb} MB to {disk_mb()} MB)", "giving 1." in str(both) and disk_mb() < mb - 1000, both)
    check("CPU, memory and disk are as set", is_size(1, 1536, disk + 2), size())
    check("files are still there", vm("shell", VM, "cat ~/kept")[1] == "kept")
    vm("set", VM, "--cpu", "2", "--mem", "2G")
    vm("shell", VM, waste)
    mb = disk_mb()
    kill(read(f"{DATA}/machines/{VM}/pid"))
    check("ls notices a crash", re.search(rf"{VM} +ubuntu +stopped", vm("ls")[1]), vm("ls"))
    code, out, err = vm("shell", VM, "cat ~/kept; sudo dmesg | awk '/EXT4-fs.*(error|corrupt)/'")
    check("shell starts the machine again after a crash", code == 0 and out == "kept", (out, err))
    check(f"and gives the space back as well ({mb} MB to {disk_mb()} MB)", "giving 1." in err and disk_mb() < mb - 1000, err)
    os.makedirs(f"{HOME}/init", exist_ok=True)
    write(f"{HOME}/init/again.txt", "sibling")
    check("/mnt/c is there again", vm("shell", VM, f"cat {LINUX_HOME}/init/again.txt")[1] == "sibling")
    vm("stop", VM)

    starting = subprocess.Popen([EXE, "start", VM], env=ENV, stdin=subprocess.DEVNULL, stderr=subprocess.PIPE)
    time.sleep(4)
    t = time.time()
    code, _, err = vm("stop", VM, "--force")
    check("stop --force works during a start", code == 0 and time.time() - t < 5 and qemus() == before - 1, err)
    err = starting.communicate(timeout=60)[1].decode()
    check("the interrupted start says so", starting.returncode == 1 and "stopped while starting" in err, err)

    vm("set", VM, "--mem", "900G")
    code, _, err = vm("start", VM)
    check("too much memory is explained", code == 1 and f"vm set {VM} --mem" in err, err)
    check("to programs as well", notices("start", VM)[2][-1].get("code") == "memory")
    vm("set", VM, "--mem", "2G")


def starts_at_once():
    vm("shell", VM, "echo -1 | sudo tee /proc/sys/fs/binfmt_misc/vm-run; sudo rm /usr/local/lib/vm-run-*")
    seen = at_once(8, "start", VM)
    check("many starts at once set the machine up once", len(seen) > 3 and all(err == "" for _, _, err in seen), seen)
    check("Windows programs run after that", "Windows" in vm("shell", VM, "cmd.exe /c ver")[1])


def login_shell():
    """The user can take another shell, even one that is not like bash."""
    vm("shell", VM, f"sudo apt-get update -q && sudo apt-get install -yq fish && sudo chsh -s /usr/bin/fish {USER}; echo one > ~/changes; mkdir -p ~/www && echo web > ~/www/index.html")
    write(f"{HOME}/shared/shell", "from Windows\n")
    vm("stop", VM)
    code, _, err = vm("start", VM)
    check("a machine starts when the shell of its user is fish", code == 0 and "cannot use" not in err, err)
    out = vm("shell", VM, f"string length $FISH_VERSION >/dev/null; and cat {LINUX_HOME}/shared/shell; and cmd.exe /c ver")[1]
    check("and has C: and Windows programs", out.startswith("from Windows") and "Microsoft Windows" in out, out)
    vm("shell", VM, "cd ~/www; setsid python3 -m http.server 18005 >/dev/null 2>&1 </dev/null &")
    time.sleep(3)
    web = run(["/mnt/c/Windows/System32/curl.exe", "-sS", "--max-time", "10", "http://localhost:18005/"])
    check("and its ports", web.stdout.strip() == b"web", (web, vm("port", VM)))
    find_drive()
    powershell(r"Get-Content V:\home\tester\changes")
    vm("shell", VM, "echo two > ~/changes")
    time.sleep(3)
    check("the drive follows changes", powershell(r"Get-Content V:\home\tester\changes") == "two")
    vm("shell", VM, f"sudo chsh -s /bin/bash {USER}")


def regression_fb20261231c_groups_of_an_init_script():
    group = f"late{int(time.time())}"  # a new one each time, the machine may be kept
    write(f"{HOME}/init/group.sh", f"sudo groupadd {group}\nsudo usermod -aG {group} $USER\n")
    out = vm("init", VM, f"{WINDOWS_HOME}\\init\\group.sh", "--", "id -nG")
    check("the command after an init script has the groups that the script added", out[0] == 0 and group in out[1].split(), out)


def programs():
    """What VDITerm uses."""
    code, out, seen = notices("ls")
    m = json.loads(out)[0]
    check("--json ls", code == 0 and seen == [] and (m["name"], m["state"], m["cpus"], m["memoryMB"], m["diskGB"], m["resized"]) == (VM, "running", 2, 2048, 20, False)
          and 0.5 < m["usedGB"] < 20 and re.fullmatch("[A-Z]:", m["drive"]), (code, out, seen))
    vm("set", VM, "--cpu", "1")
    check("it tells that the CPUs change with the next start", json.loads(notices("ls")[1])[0]["resized"])
    vm("set", VM, "--cpu", "2")
    check("or that they do not", not json.loads(notices("ls")[1])[0]["resized"])
    code, out, seen = notices("port", VM, "28123:80")
    check("--json port", code == 0 and {"windows": 28123, "machine": 80, "problem": "", "added": True} in json.loads(out), (code, out, seen))
    notices("port", VM, "28123", "--remove")
    code, out, seen = notices("stop", VM)
    check("--json stop", code == 0 and out == "" and all(n["event"] == "compacting" for n in seen), (code, out, seen))
    code, out, seen = notices("run", VM, "true")
    check("run does not start the machine", code == 1 and [n.get("code") for n in seen] == ["off"], (code, out, seen))
    code, out, seen = notices("shell", VM, "cat; echo; exit 7", stdin=b"in")
    check("a program sees the start of the machine, and only then the command", (code, out) == (7, "in") and [n["event"] for n in seen] == ["starting", "ready"], (code, out, seen))
    check("run uses a machine that is on", vm("run", VM, "cat; exit 6", stdin=b"in")[:2] == (6, "in"))
    for args, expected in [(["shell", "nothere"], "missing"), (["new", VM], "exists"), (["port", VM, "x"], "usage")]:
        code, out, seen = notices(*args)
        check(f"--json {' '.join(args)}", code == (2 if expected == "usage" else 1) and [(n["event"], n.get("code")) for n in seen] == [("error", expected)], (code, out, seen))


class Watch:
    """vm --json watch, which vm-gui.exe listens to."""

    def __init__(self):
        self.lines, self.now = 0, {}
        self.process = subprocess.Popen([EXE, "--json", "watch"], env=ENV, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
        threading.Thread(target=self.listen, daemon=True).start()

    def listen(self):
        for line in self.process.stdout:
            self.now = {m["name"]: m for m in json.loads(line)}
            self.lines += 1

    def sees(self, right, name=VM, seconds=20):
        """Waits until this is right about a machine."""
        end = time.time() + seconds
        while time.time() < end:
            if name in self.now and right(self.now[name]):
                return True
            time.sleep(0.1)
        return False


def watched():
    """What vm-gui.exe shows, and two machines that want the same ports."""
    def serve(name, port, text):
        vm("shell", name, f"mkdir -p ~/at{port}; echo {text} > ~/at{port}/index.html; "
           f"sudo setsid python3 -m http.server {port} --directory ~/at{port} >/dev/null 2>&1 </dev/null &")

    def get(port):
        return run(["/mnt/c/Windows/System32/curl.exe", "-sS", "--max-time", "5", f"http://localhost:{port}/"]).stdout.decode().strip()

    def answers(port, text):
        end = time.time() + 10
        while time.time() < end and get(port) != text:
            time.sleep(0.2)
        return get(port) == text

    def port_of(machine, port):
        return next((p for p in machine["ports"] if p["windows"] == port), {})

    def its_handles():
        return int(powershell(f"(Get-Process -Id {read(f'{DATA}/machines/{VM}/pid')}).HandleCount"))

    other = "other"
    w = Watch()
    check("watch shows a machine that is on", w.sees(lambda m: m["state"] == "running" and m["heldMB"] > 200 and re.fullmatch("[A-Z]:", m["drive"])), w.now)
    handles = its_handles()
    vm("shell", VM, "timeout 12 sh -c 'while :; do :; done' >/dev/null 2>&1 </dev/null &")
    check("one busy CPU of two is half of the load", w.sees(lambda m: 42 <= m.get("load", 0) <= 65), w.now)
    check("and then it is idle again", w.sees(lambda m: m.get("load", 0) <= 10, seconds=40), w.now)
    vm("set", VM, "--cpu", "1")
    check("watch tells that the CPUs change with the next start", w.sees(lambda m: m["resized"] and m["cpus"] == 1), w.now)
    vm("set", VM, "--cpu", "2")
    check("or that they do not", w.sees(lambda m: not m["resized"]), w.now)
    grown = its_handles() - handles
    check(f"QEMU does not pay for it ({grown} handles, {w.lines} lines)", grown < 20)

    code, _, err = vm("new", other, "--user", USER, "--mem", "1024M", timeout=600)
    check("watch shows a new machine", code == 0 and w.sees(lambda m: m["state"] == "running", other), (err, w.now))
    for name in (VM, other):
        serve(name, 22, name)
        serve(name, 18200, name)
        w.sees(lambda m: port_of(m, 18200), name)
    check("the first machine has the port", get(18200) == VM and not port_of(w.now[VM], 18200)["problem"], w.now)
    check("the second one is told so", "in use" in port_of(w.now[other], 18200)["problem"], w.now)
    vm("port", other, "28200:18200")
    check("and gets it at another number", answers(28200, other) and w.sees(lambda m: port_of(m, 28200).get("added"), other), w.now)
    check("port 22 of both stays in the machines", not any(port_of(w.now[name], 22) for name in (VM, other)), w.now)
    vm("port", VM, "2201:22")
    vm("port", other, "2202:22")
    check("until the user gives them numbers", answers(2201, VM) and answers(2202, other), w.now)
    vm("port", VM, "2201", "--remove")
    vm("shell", VM, "sudo pkill -f http.server")
    check("the second machine gets the port when the first one leaves it", answers(18200, other) and w.sees(lambda m: not port_of(m, 18200)["problem"], other), w.now)

    vm("rm", other, "--yes")
    vm("stop", VM)
    check("watch shows that a machine is off, and that one is gone", w.sees(lambda m: m["state"] == "stopped" and "heldMB" not in m) and other not in w.now, w.now)
    w.process.stdin.close()
    check("watch ends with the program that asked", w.process.wait(timeout=10) == 0)
    vm("start", VM)


def updates():
    """A machine that is on, while there is a newer release. The releases are on this computer."""
    asked, files = [], {}

    class Releases(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            asked.append(self.path)
            self.send_response(200 if self.path in files else 404)
            self.send_header("Content-Length", str(len(files.get(self.path, b""))))
            self.end_headers()
            self.wfile.write(files.get(self.path, b""))

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Releases)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    url = f"http://127.0.0.1:{server.server_port}"
    os.makedirs("/tmp/vm-e2e-releases", exist_ok=True)

    def build(version):
        path = f"/tmp/vm-e2e-releases/{version}.exe"
        subprocess.run(["go", "build", "-trimpath", "-ldflags", f"-s -w -X main.version={version} -X main.releases={url} -X main.qemuReleases={url}", "-o", path, "."],
                       cwd=SOURCE, env=os.environ | {"GOOS": "windows", "GOARCH": "amd64", "CGO_ENABLED": "0"}, check=True)
        return path

    def publish(version, program):
        path = f"/tmp/vm-e2e-releases/{version}.zip"
        with zipfile.ZipFile(path, "w") as z:
            z.write(program, "vm.exe")
        files[f"/download/v{version}/vm-{version}-windows-amd64.zip"] = open(path, "rb").read()
        files["/latest/download/latest.txt"] = f"{version}\n{hashlib.sha256(open(program, 'rb').read()).hexdigest()}  vm.exe\n".encode()

    old, new = build("98.0.0"), build("99.0.0")
    vm("stop", VM)
    real = f"{HOME}/vm-e2e.real"
    os.rename(EXE, real)
    shutil.copy(old, EXE)
    try:
        for path in glob.glob(f"{DATA}/qemu-*/"):
            shutil.rmtree(path)
        os.rename(f"{HOME}/{QEMU}", f"{HOME}/away.zip")
        files[f"/download/linzeyan/vm/{QEMU.removesuffix('-windows-amd64.zip')}/{QEMU}"] = open(f"{HOME}/away.zip", "rb").read()
        code, out, seen = notices("start", VM)
        check("without QEMU the machine does not start", code == 1 and [n.get("code") for n in seen] == ["no qemu"], (code, out, seen))
        code, out, seen = notices("qemu", "download")
        check("QEMU is downloaded", code == 0 and json.loads(out)["path"] and {(n["event"], n.get("code")) for n in seen} == {("downloading", "qemu")}
              and "text" in seen[0] and seen[-1]["percent"] == 100, (code, out, seen))
        shutil.rmtree(glob.glob(f"{DATA}/qemu-*/")[0])
        asked.clear()
        code, out, seen = notices("start", VM)
        check("and from then on without a question", code == 0 and asked == [p for p in files if "qemu" in p] and seen[-1]["event"] == "ready", (code, asked, seen))

        vm("update", "on")
        publish("99.0.0", new)
        helper, t = tasks("vm-e2e.exe"), time.time()
        while vm("version")[1] == "98.0.0" and time.time() - t < 100:
            time.sleep(3)
        check(f"a machine that is on installs a newer version ({time.time() - t:.0f} s)", vm("version")[1] == "99.0.0" and tasks("vm-e2e.exe") == helper,
              (vm("version"), read(f"{DATA}/machines/{VM}/helper.log")))
        code, out, err = vm("shell", VM, f"ls {LINUX_HOME} && cmd.exe /c ver")
        check("the new command works with the helper of the old version", code == 0 and "vm-e2e.exe" in out and "Microsoft Windows" in out and qemus() > 0, (code, out, err))
        check("the old version stays as long as it runs", len(glob.glob(f"{EXE}.*.old")) == 1, os.listdir(HOME))
        publish("98.5.0", old)
        vm("stop", VM)
        code, out, err = vm("update")
        check("an older release is not installed", code == 0 and "99.0.0 is the newest" in err and vm("version")[1] == "99.0.0", (code, err))
        check("then the old version is removed", not glob.glob(f"{EXE}.*.old"), os.listdir(HOME))
        check("the machine starts with the new version", vm("start", VM)[0] == 0 and vm("shell", VM, "echo fine")[1] == "fine")
        vm("stop", VM)
    finally:
        server.shutdown()
        vm("update", "off")
        os.replace(f"{HOME}/away.zip", f"{HOME}/{QEMU}")
        os.replace(real, EXE)


def new_for_a_program():
    """One command makes a small machine, sets it up and leads to a shell, as a new machine in VDITerm."""
    write(f"{HOME}/init/ubuntu.sh", "echo setting up; echo oops >&2; cat; echo kept > ~/kept\n")
    code, out, seen = notices("new", "--cpu", "1", "--mem", "1G", "--disk", "10G", "--init", f"{WINDOWS_HOME}\\init\\ubuntu.sh",
                              "--", "sh", "-c", "cat; cat ~/kept; nproc; lsblk -bdno SIZE /dev/vda; echo $(id -un) $(hostname); exit 4", stdin=b"typed\n")
    check("new with sizes, an init script and a command, but without names", (code, out.split("\n")) == (4, ["setting up", "oops", "typed", "kept", "1", str(10 << 30), "dev ubuntu"]), (code, out, seen))
    check("and says how far it is", [n["event"] for n in seen if n["event"] != "downloading"] == ["starting", "ready", "init", "done"], seen)
    check("errors of the init script are in its log", "oops" in read(f"{DATA}/machines/ubuntu/init.log"))
    check("--json rm", notices("rm", "ubuntu", "--yes")[0] == 0 and "\nubuntu " not in vm("ls")[1], vm("ls"))


SYSTEMS = {
    "ubuntu26": "ubuntu", "debian": "debian", "fedora": "fedora", "arch": "arch", "alpine": "alpine",
    "rocky": "rocky", "alma": "almalinux", "opensuse": "opensuse-leap",
}


def system(name):
    """Everything that depends on which Linux it is."""
    def sh(command):
        return vm("shell", name, command)[1]

    def windows(program, *args):
        r = run([f"/mnt/c/Windows/System32/{program}", *args], timeout=60, cwd="/mnt/c")
        return (r.stdout + r.stderr).decode(errors="replace").strip()

    if os.path.exists(f"{DATA}/machines/{name}/vm.json"):
        vm("rm", name, "--yes")
    write(f"{HOME}/shared/from-windows", "hello")
    write(f"{HOME}/init/system.sh", "echo $BASH_VERSION > ~/bash\n")
    t = time.time()
    code, out, seen = notices("new", "--os", name, "--user", USER, "--init", f"{WINDOWS_HOME}\\init\\system.sh", timeout=600)
    check("the init script does not wait for another one", out == "", out)
    seen = [n for n in seen if n["event"] != "downloading"]
    check(f"new --os {name} ({time.time() - t:.0f} s)", code == 0 and [n["event"] for n in seen] == ["starting", "ready", "init", "done", "done"], seen)
    if code:
        print(read(f"{DATA}/machines/{name}/serial.log")[-3000:], read(f"{DATA}/machines/{name}/helper.log")[-1000:])
        vm("rm", name, "--yes")
        return
    check("ls shows the system", re.search(rf"^{name} +{name} +running", vm("ls")[1], re.M), vm("ls"))
    check("nothing in it listens at port 22", sh(AT_22) == "0", sh("cat /proc/net/tcp /proc/net/tcp6"))
    out = sh(". /etc/os-release; echo $ID $(id -un) $(id -u) $(id -g) $(sudo id -un) $(uname -n) $SHELL $(nproc)")
    check("a user of our own with sudo and bash", out == f"{SYSTEMS[name]} {USER} 1000 1000 root {name} /bin/bash 2", out)
    size = "df -k / | awk 'NR==2 {print int($2 / 1048576)}'"
    check("the whole disk is used", int(sh(size)) >= 18, sh("df -k /; lsblk"))
    pages = "sudo gzip -c /proc/kpageflags | gzip -d | od -An -v -t u8 -w8 | awk 'int($1 / 1024) % 2 {n++} END {print int(n / 256)}'"
    check("Linux tells which memory is free", int(sh(pages) or 0) > 500, vm("shell", name, pages))
    source = read(f"{SOURCE}/machine.go").split("strings.Fields(`")[1].split("`")[0].split()
    names = set(sh("cut -d: -f1 /etc/passwd /etc/group").split()) - {USER} - set(source)
    check("names that are taken are refused", not names, sorted(names))
    check("the init script runs with bash", re.match(r"\d", sh("cat ~/bash")), sh("cat ~/bash"))
    sh(f"echo back > {LINUX_HOME}/shared/from-linux")
    check("/mnt/c", sh(f"cat {LINUX_HOME}/shared/from-windows") == "hello" and read(f"{HOME}/shared/from-linux") == "back\n", sh("mount"))
    check("Windows programs", sh("cmd.exe /c echo from windows").strip() == "from windows", vm("shell", name, "cmd.exe /c echo from windows; ls -la /usr/local/bin /usr/local/lib"))
    if sh("ls -d /run/systemd/system"):
        out = sh("sudo systemctl restart systemd-binfmt; cmd.exe /c echo from windows; ls /proc/sys/fs/binfmt_misc /etc/binfmt.d")
        check("Windows programs after an update of packages", out.startswith("from windows"), out)
    check("wslpath", sh("wslpath -w /mnt/c/Users") == "C:\\Users", sh("wslpath -w /mnt/c/Users"))
    needs = "for p in tar gzip; do command -v $p >/dev/null || echo no $p; done; command -v curl wget >/dev/null || echo no curl"
    check("what VS Code needs for Remote - SSH is there", sh(needs) == "", sh(needs))
    find_drive(name)
    path = f"{V}\\home\\{USER}\\v"
    sh("echo one > ~/v")
    check(f"drive {V}", (out := windows("cmd.exe", "/c", "type", path)) == "one", out)
    sh("sleep 1; echo two > ~/v; sleep 1")
    check("Windows sees a change at once", (out := windows("cmd.exe", "/c", "type", path)) == "two", out)
    # Rocky has Cockpit, a page to manage it with.
    own = [p["machine"] for p in json.loads(notices("port", name)[1])]
    check("no other ports than the system is known for", own == [9090] * (name == "rocky"), own)
    sh("mkdir ~/www; echo served > ~/www/index.html; setsid python3 -m http.server 18400 --directory ~/www >/dev/null 2>&1 </dev/null &")
    time.sleep(4)
    out = windows("curl.exe", "-sS", "--max-time", "10", "http://localhost:18400/")
    check("ports", out == "served", (out, vm("port", name)))
    code, _, err = vm("set", name, "--disk", "24G")
    check("the disk grows while the machine is on", code == 0 and int(sh(size)) >= 21, (code, err, sh("df -k /; lsblk")))
    t = Terminal("shell", name)
    t.send("echo [$TERM] $(stty size)\r")
    check("a terminal", t.expect(r"\[xterm-256color\] 40 100"), repr(t.seen[-600:]))
    t.send("exit 5\r")
    check("its exit code", t.code() == 5)
    time.sleep(35)
    log = read(f"{DATA}/machines/{name}/helper.log")
    check("nothing has ended in the background", " ended: " not in log, log)
    t = time.time()
    code, _, err = vm("stop", name)
    check(f"it shuts down by itself ({time.time() - t:.0f} s)", code == 0 and time.time() - t < 17, err)
    t = time.time()
    code, _, seen = notices("start", name)
    check(f"start ({time.time() - t:.0f} s)", code == 0 and [n["event"] for n in seen] == ["starting", "ready"], seen)
    check("/mnt/c and Windows programs after that", sh(f"cat {LINUX_HOME}/shared/from-windows; echo; cmd.exe /c echo again").split() == ["hello", "again"])
    check("still nothing listens at port 22", sh(AT_22) == "0", sh("cat /proc/net/tcp /proc/net/tcp6"))
    vm("rm", name, "--yes")


def wait_gone(name):
    """The processes with this name that are still there after 3 seconds."""
    for _ in range(6):
        if not (left := tasks(name)):
            break
        time.sleep(0.5)
    return left


AT_22 = "awk '$4 == \"0A\" && $2 ~ /:0016$/' /proc/net/tcp /proc/net/tcp6 | wc -l"


def ssh():
    def ssh_exe():
        return run(["/mnt/c/Windows/System32/OpenSSH/ssh.exe", "-F", f"{WINDOWS_HOME}\\.ssh\\config", "-o", "BatchMode=yes", f"vm-{VM}", "hostname"], env=ENV, text=True, timeout=60)

    r = ssh_exe()
    check(f"ssh vm-{VM} works, as VS Code does it", r.stdout.strip() == VM, r.stderr)
    check("the user's own SSH config is kept", "Host mine" in read(f"{HOME}/.ssh/config"), read(f"{HOME}/.ssh/config"))
    known = read(f"{HOME}/.config/vm/known_hosts")
    check("the config folder has the public key of the machine", re.search(rf"^vm-{VM} ssh-ed25519 \S+$", known, re.M), known)
    seen = at_once(12, "run", VM, "echo in")
    check("many log in at the same time", len(seen) > 5 and all(out.strip() == "in" for _, out, _ in seen), seen)

    check("nothing in the machine listens at port 22", vm("shell", VM, AT_22)[1] == "0", vm("shell", VM, "ss -ltn"))
    vm("shell", VM, "echo AllowUsers nobody | sudo tee /etc/ssh/sshd_config.d/own.conf; rm -rf ~/.ssh; sudo systemctl enable --now ssh")
    out = vm("shell", VM, AT_22)
    check("the user can run an SSH server, which does not have to let us in", int(out[1]) > 0 and ssh_exe().stdout.strip() == VM, out)
    vm("port", VM, "28022:22")
    banner = run(["/mnt/c/Windows/System32/curl.exe", "-s", "-m", "2", "telnet://localhost:28022"]).stdout
    check("and can open it to Windows", banner.startswith(b"SSH-2.0-") and "localhost:22 " not in vm("port", VM)[1], (banner, vm("port", VM)))
    vm("port", VM, "28022", "--remove")
    vm("shell", VM, "sudo systemctl disable --now ssh.service ssh.socket; sudo rm /etc/ssh/sshd_config.d/own.conf")


def old_machine():
    """vm 0.3.3 and older logged in through a port of Windows, to the SSH server of the system. Makes the machine like that."""
    folder = f"{DATA}/machines/{VM}"

    def saved_port():
        return json.loads(read(f"{folder}/vm.json")).get("sshPort")

    def open_port():
        out = run(["/mnt/c/Windows/System32/netstat.exe", "-ano", "-p", "TCP"]).stdout.decode(errors="replace")
        return re.search(rf"127\.0\.0\.1:28222 .*LISTENING +{read(f'{folder}/pid')}\s", out) is not None

    vm("shell", VM, "mkdir -p ~/.ssh; cat /etc/vm/authorized_keys > ~/.ssh/authorized_keys; sudo install -m 600 /etc/vm/host_ed25519 /etc/ssh/ssh_host_ed25519_key; "
       "sudo systemctl enable ssh; sudo systemctl disable vm-login; sudo rm -r /etc/vm /etc/systemd/system/vm-login.* /usr/local/lib/vm-* /usr/local/sbin/vm-login; sync")
    vm("stop", VM)
    settings, seed = json.loads(read(f"{folder}/vm.json")), read(f"{folder}/seed/user-data")
    write(f"{folder}/vm.json", json.dumps(settings | {"sshPort": 28222}))
    write(f"{folder}/seed/user-data", "#cloud-config\n" + json.dumps(json.loads(seed.split("\n", 1)[1]) | {"bootcmd": []}))
    code, _, seen = notices("start", VM)
    check("an old machine is changed when it starts", code == 0 and [n["event"] for n in seen] == ["starting", "ready"] and saved_port() is None and open_port(), (code, seen, saved_port(), open_port()))
    vm("stop", VM)
    code, _, seen = notices("start", VM)
    check("and has no port open from then on", code == 0 and [n["event"] for n in seen] == ["starting", "ready"] and not open_port() and vm("shell", VM, "cmd.exe /c ver")[1].startswith("Microsoft"), (code, seen, open_port()))
    check("its own SSH server stays on", int(vm("shell", VM, AT_22)[1]) > 0)


def until(right, seconds=60):
    end = time.time() + seconds
    while time.time() < end and not right():
        time.sleep(0.1)
    return right()


def listen(what, *args, name=VM):
    """A command that goes on until its stdin is closed."""
    return subprocess.Popen([EXE, "--json", what, name, *args], env=ENV, stdin=subprocess.PIPE, stdout=subprocess.PIPE)


def watch_all(what, name=VM):
    """The command, and what its last line said."""
    watching, now = listen(what, "watch", name=name), {}

    def read_all():
        for line in watching.stdout:
            now.clear()
            now.update(json.loads(line))

    threading.Thread(target=read_all, daemon=True).start()
    return watching, now


def page(address):
    return run(["/mnt/c/Windows/System32/curl.exe", "-sS", "--max-time", "5", f"http://{address}/"]).stdout.strip()


def docker():
    """Docker in the machine, and what vm-gui.exe needs of it. Downloads 130 MB."""
    def container(name="web"):
        return next((c for c in now.get("containers", []) if c["name"] == name), {})

    log = []
    t = time.time()
    code, out, seen = notices("docker", VM, "on", timeout=1200)
    percents = [n["percent"] for n in seen if (n["event"], n.get("code")) == ("downloading", "docker")]
    check(f"docker on ({time.time() - t:.0f} s)", code == 0 and json.loads(vm("--json", "ls")[1])[0]["docker"], (code, out, seen))
    check("it tells how far the download is", percents == sorted(percents) and percents[-1:] == [100] or not percents, percents)
    watching, now = watch_all("docker")
    check("watch shows that Docker is on, with nothing in it", until(lambda: now.get("on") and not now["containers"]), now)

    code, out, seen = notices("docker", VM, "pull", "busybox", timeout=600)
    check("an image is downloaded, and it tells how far", code == 0 and seen[-1].get("percent") == 100, (code, out, seen))
    code, out, seen = notices("docker", VM, "pull", "vm-e2e/nothere")
    check("or why not", code == 1 and [n["event"] for n in seen][-1:] == ["error"], (code, out, seen))
    folder = f"{LINUX_HOME}/shared/page"
    write(f"{HOME}/shared/page/index.html", "page from Windows")
    out = vm("run", VM, f"docker run -d --name web -p 18080:80 -v {folder}:/w busybox sh -c 'echo hello; exec httpd -f -h /w'")
    check("docker works without sudo", out[0] == 0, out)
    check("watch shows the container and its port", until(lambda: container().get("state") == "running" and container()["ports"] == [18080]), now)
    check("a folder of Windows in a container, at localhost", until(lambda: page("localhost:18080") == b"page from Windows"), page("localhost:18080"))
    check("and by its name", until(lambda: page("web.localhost") == b"page from Windows"), (now, page("web.localhost")))
    vm("run", VM, "docker exec -d web timeout 15 sh -c 'while :; do :; done'")
    check("one busy CPU of two is half of the load", until(lambda: 40 <= container().get("load", 0) <= 65), now)

    logs = listen("docker", "logs", "web")
    threading.Thread(target=lambda: log.extend(logs.stdout), daemon=True).start()
    check("the log of a container", until(lambda: log == [b"hello\n"]), log)
    vm("run", VM, "docker restart -t 1 web")
    check("goes on when it is started again", until(lambda: log == [b"hello\n"] * 2), log)
    logs.stdin.close()
    check("and ends with the program that asked", logs.wait(timeout=10) == 0)

    code, out, err = vm("docker", VM, "off")
    check("docker off", code == 0 and until(lambda: now.get("on") is False) and page("localhost:18080") == b"", (code, out, err, now))
    vm("docker", VM, "on")
    check("the container is still there when it is on again", until(lambda: container().get("state") == "exited"), now)
    vm("run", VM, "docker rm -f web; docker image rm busybox")
    check("and gone when it is deleted", until(lambda: now.get("on") and not now["containers"] and not now["images"]), now)
    watching.stdin.close()
    check("watch ends with the program that asked too", watching.wait(timeout=10) == 0)
    vm("docker", VM, "off")


def manifest(name, kind, more=""):
    return f"""apiVersion: apps/v1
kind: {kind}
metadata: {{name: {name}}}
spec:
  {more}
  selector: {{matchLabels: {{app: {name}}}}}
  template:
    metadata: {{labels: {{app: {name}}}}}
    spec:
      containers:
      - name: httpd
        image: busybox
        command: [sh, -c, "echo hello; mkdir -p /w; echo page >/w/index.html; exec httpd -f -h /w"]
---
apiVersion: v1
kind: Service
metadata: {{name: {name}}}
spec:
  selector: {{app: {name}}}
  ports: [{{port: 80}}]
""".encode()


def ready(now, name):
    """How many pods of a workload are ready, and how many there should be."""
    return next(((w["ready"], w["wanted"]) for w in now.get("workloads", []) if w["name"] == name), None)


def kubernetes():
    """Kubernetes in the machine alone, with the images of its Docker. Downloads 120 MB, and Docker if it is not there."""
    t = time.time()
    code, out, seen = notices("kubernetes", VM, "on", timeout=1800)
    check(f"kubernetes on ({time.time() - t:.0f} s)", code == 0 and json.loads(vm("--json", "ls")[1])[0]["kubernetes"], (code, out, seen))
    watching, now = watch_all("kubernetes")
    check("watch shows the node", until(lambda: [(n["ready"], n["server"]) for n in now.get("nodes", [])] == [(True, True)], 120), now)
    out = vm("run", VM, "kubectl apply -f -", stdin=manifest("site", "Deployment", "replicas: 2"))
    check("kubectl works without sudo, and without a warning", out[0] == 0 and out[2] == "", out)
    check("two pods run", until(lambda: ready(now, "site") == (2, 2), 180), now)
    check("the service has a name", until(lambda: page("site.default.k8s.localhost") == b"page"), now.get("services"))
    check("what Kubernetes itself listens on is not at localhost on Windows", "10250" not in vm("port", VM)[1], vm("port", VM))
    pod, log = next(p["name"] for p in now["pods"] if p["name"].startswith("site-")), []
    logs = listen("kubernetes", "logs", "default", pod, "httpd")
    threading.Thread(target=lambda: log.extend(logs.stdout), daemon=True).start()
    check("the log of a pod", until(lambda: log == [b"hello\n"]), log)
    logs.stdin.close()
    containers, seen = watch_all("docker")
    check("Docker shows whose container it is, without the empty ones", until(lambda: f"default/{pod}/httpd" in [c["pod"] for c in seen.get("containers", [])])
          and not [c for c in seen["containers"] if c["name"].startswith("k8s_POD_")], seen)
    containers.stdin.close()
    watching.stdin.close()
    vm("stop", VM)
    vm("start", VM)
    watching, now = watch_all("kubernetes")
    check("everything runs again after a restart", until(lambda: ready(now, "site") == (2, 2), 180) and until(lambda: page("site.default.k8s.localhost") == b"page"), now)
    code, out, err = vm("kubernetes", VM, "off")
    check("kubernetes off, with its containers", code == 0 and until(lambda: now.get("on") is False) and vm("run", VM, "docker ps -q")[1] == "", (code, out, err, now))
    watching.stdin.close()


def cluster():
    """Two machines, one of them the one that is there. Needs 3 GB of free memory more than the others."""
    vm("kubernetes", VM, "off")
    try:
        t = time.time()
        code, out, err = vm("cluster", "lot", "new", "--nodes", "2", "--mem", "2G", VM, timeout=1800)
        check(f"cluster new ({time.time() - t:.0f} s)", code == 0, (code, out, err))
        machines = {m["name"]: m for m in json.loads(vm("--json", "ls")[1])}
        check("one machine was made for it, the one with more CPUs has the server", [(n, m["cluster"], m["kubernetes"], m["madeForCluster"]) for n, m in sorted(machines.items())]
              == [(VM, "lot", True, False), ("lot-1", "lot", False, True)], machines)
        watching, now = watch_all("kubernetes")
        check("two nodes are ready", until(lambda: [n["ready"] for n in now.get("nodes", [])] == [True, True], 180), now)
        vm("run", VM, "kubectl delete deployment,service site --ignore-not-found")
        vm("run", VM, "kubectl apply -f -", stdin=manifest("everywhere", "DaemonSet"))
        check("a pod runs on each", until(lambda: ready(now, "everywhere") == (2, 2), 300), now)
        out = vm("run", VM, "for ip in $(kubectl get pods -l app=everywhere -o jsonpath='{.items[*].status.podIP}'); do curl -s --max-time 10 http://$ip/; done")
        check("the server reaches the pods of both", out[1].split() == ["page", "page"], out)
        check("the service has a name", until(lambda: page("everywhere.default.k8s.localhost") == b"page"), now.get("services"))
        watching.stdin.close()
        watching.wait(timeout=10)
        code, out, err = vm("cluster", "lot", "stop")
        check("cluster stop", code == 0 and not tasks("vm-e2e.exe"), (code, out, err, tasks("vm-e2e.exe")))
        vm("cluster", "lot", "start", timeout=600)
        watching, now = watch_all("kubernetes")
        check("everything runs again", until(lambda: ready(now, "everywhere") == (2, 2), 300), now)
        watching.stdin.close()
    finally:
        code, out, err = vm("cluster", "lot", "rm", "--yes", timeout=600)
    left = [(m["name"], m["cluster"]) for m in json.loads(vm("--json", "ls")[1])]
    check("cluster rm keeps the machine that was there, without k3s", code == 0 and left == [(VM, "")] and vm("shell", VM, "[ -e /usr/local/bin/k3s ]")[0] == 1, (code, out, err, left))


def main():
    code, out, err = vm("ls")
    check("ls works before anything exists", code == 0 and out.startswith("NAME") and "\n" not in out, (code, out, err))
    code, out, seen = notices("qemu")
    check("there is no QEMU yet", code == 0 and json.loads(out) == {"path": ""} and seen == [], (code, out, seen))
    code, out, seen = notices("new", VM)
    check("a program is told so", code == 1 and [(n["event"], n.get("code")) for n in seen] == [("error", "no qemu")], (code, out, seen))
    code, _, err = vm("new", VM)
    check("and so is a script, before anything is made", code == 1 and "vm qemu download" in err and not os.path.exists(f"{DATA}/machines"), err)
    shutil.copy(f"{os.path.dirname(sys.argv[1])}/{QEMU}", HOME)
    code, out, seen = notices("qemu")
    check("the zip next to vm.exe is used", code == 0 and re.search(r"\\vm\\qemu-\w{8}$", json.loads(out)["path"]) and seen == [], (code, out, seen))
    check("version", re.fullmatch(r"\d+\.\d+\.\d+", vm("version")[1]) and json.loads(notices("version")[1]) == {"version": vm("version")[1], "updates": True}, vm("version"))
    vm("update", "off")
    check("a program can see that updates are off", json.loads(notices("version")[1])["updates"] is False, notices("version"))
    code, _, err = vm()
    check("vm without a machine says how to make one", code == 1 and "vm new" in err, err)
    code, _, err = vm("new", "../x")
    check("a bad name is refused", code == 1 and "cannot be a machine name" in err, err)
    code, _, err = vm("new", VM, "--user", "root")
    check("so is a bad user name", code == 1 and "cannot be the user name" in err and not os.path.exists(f"{DATA}/machines"), err)
    code, _, err = vm("rm", "nothere", "--yes")
    check("rm of an unknown machine fails", code == 1 and "no machine called" in err, err)

    before = qemus()
    write(f"{HOME}/.ssh/config", "Host mine\n  Port 1\n")
    write(f"{HOME}/init/part.txt", "sibling")
    write(f"{HOME}/init/init.sh", "echo setting up\r\ncat part.txt > ~/part\r\necho run >> ~/runs\r\nexit ${1:-3}\r\n")
    code, _, err = vm("new", VM, "--init", "C:\\not\\there.sh")
    check("a missing init script is noticed before anything is made", code == 1 and not os.path.exists(f"{DATA}/machines/{VM}"), err)
    t = time.time()
    code, out, err = vm("new", VM, "--user", USER, "--init", f"{WINDOWS_HOME}\\init\\init.sh")
    check("a failing init script is reported, the machine is kept", code == 1 and "exit code 3" in err and "vm init" in err, err)
    part = vm("shell", VM, "cat ~/part")
    check("the init script ran next to its own files", "setting up" in out and part[1] == "sibling", (out, part))
    check("its output is kept", "setting up" in read(f"{DATA}/machines/{VM}/init.log"))
    check("ls says that it has not finished", "running, init unfinished" in vm("ls")[1], vm("ls"))
    err = vm("start", VM)[2]
    check("and so does start", f"vm init {VM}" in err, err)
    write(f"{HOME}/init/init.sh", read(f"{HOME}/init/init.sh").replace("exit ${1:-3}", "exit 0"))
    code, _, err = vm("init", VM)
    check("vm init knows the script and runs it again", code == 0 and vm("shell", VM, "cat ~/runs")[1] == "run\nrun", err)
    check("then it has finished", "init" not in vm("ls")[1] and '"init":"done"' in vm("--json", "ls")[1], vm("--json", "ls"))
    write(f"{HOME}/init/other.sh", "echo other > ~/other\n")
    out = vm("init", VM, f"{WINDOWS_HOME}\\init\\other.sh", "--", "cat", f"/home/{USER}/other")
    check("vm init takes another script, and a command for after it", out[:2] == (0, "other"), out)
    regression_fb20261231c_groups_of_an_init_script()
    write(f"{HOME}/init/quiet.sh", "echo start >> ~/quiet\nsleep 15\necho end >> ~/quiet\n")
    helper = tasks("vm-e2e.exe")
    cut = subprocess.Popen([EXE, "init", VM, f"{WINDOWS_HOME}\\init\\quiet.sh"], env=ENV, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    vm("shell", VM, "until [ -e ~/quiet ]; do sleep 0.1; done")
    check("ls says that a script is running", "running, init running" in vm("ls")[1], vm("ls"))
    code, _, err = vm("init", VM)
    check("a script does not run twice at once", code == 1 and "running already" in err, err)
    for pid in set(tasks("vm-e2e.exe")) - set(helper):
        kill(pid)
    cut.wait()
    check("a script that was cut off has not finished", "init unfinished" in vm("ls")[1], vm("ls"))
    code, out, err = vm("init", VM)
    check("running it again waits for what is left of it", code == 0 and "waiting for it" in out and vm("shell", VM, "cat ~/quiet")[1] == "start\nend\nstart\nend", (out, err))
    check(f"new ({time.time() - t:.0f} s)", code == 0, err)
    if code:
        return
    code, _, err = vm("new", VM)
    check("new refuses a name that is taken", code == 1 and "already exists" in err, err)
    check("ls shows it running", re.search(rf"{VM} +ubuntu +running +2 +2048 MB", vm("ls")[1]), vm("ls"))
    check("QEMU outlives the vm command", qemus() == before + 1, qemus())

    out = vm("shell", VM, ". /etc/os-release; echo $VERSION_ID $(nproc) $(free -m | awk '/Mem:/{print $2}') $(df -BG / | awk 'NR==2{print $2}') $(id -un) $(hostname) $(sudo id -un)")[1]
    m = re.match(rf"24\.04 2 (\d+) (\d+)G {USER} {VM} root$", out)
    check("Ubuntu 24.04, 2 CPUs, 2 GB, 20 GB, a user of our own with sudo", m and int(m[1]) > 1800 and int(m[2]) >= 18, out)
    check("the network and DNS work", vm("shell", VM, "timeout 20 bash -c '</dev/tcp/archive.ubuntu.com/80' && echo yes")[1] == "yes")
    check("exit codes come back", vm("shell", VM, "exit 7")[0] == 7)
    data = os.urandom(300_000)
    r = run([EXE, "shell", VM, "cat"], input=data, env=ENV, timeout=60)
    check("binary data passes both ways", r.stdout == data, (len(r.stdout), r.stderr))
    check("arguments stay separate words", vm("shell", VM, "printf", "%s|", "a b", "$HOME", "it's")[1] == "a b|$HOME|it's|")

    programs()
    new_for_a_program()
    drive_c()
    drive_v()
    no_space()
    windows_programs()
    ssh()
    helpers = tasks("vm-e2e.exe")
    check("one helper process", len(helpers) == 1, helpers)
    for pid in helpers:
        kill(pid)
    check("/mnt/c comes back when the helper was killed", vm("shell", VM, f"cat {LINUX_HOME}/init/part.txt")[1] == "sibling")

    t = Terminal()
    check("vm alone opens the only machine", t.expect(rf"{USER}@{VM}:~\$ "), repr(t.seen[-600:]))
    t.send("echo [$TERM] $(stty size)\r")
    check("terminal type and size", t.expect(r"\[xterm-256color\] 40 100"), repr(t.seen[-600:]))
    t.send("echo 中文字 😀 | tee /tmp/cjk\r")
    check("Chinese and emoji come back", t.expect(r"tee /tmp/cjk\s+中文字 😀"), repr(t.seen[-600:]))
    check("Chinese and emoji arrive", vm("shell", VM, "cat /tmp/cjk")[1] == "中文字 😀")
    t.send("sleep 100\r")
    time.sleep(1)
    t.send("\x03")
    t.send("echo code=$?\r")
    check("Ctrl+C stops the program, not vm", t.expect(r"code=130"), repr(t.seen[-600:]))
    t.send("sleep 100\r")
    time.sleep(1)
    t.send("\x1a")
    check("Ctrl+Z suspends the program", t.expect(r"Stopped"), repr(t.seen[-600:]))
    t.send("kill %1\r")
    t.resize(30, 77)
    time.sleep(1)
    t.send("clear; stty size\r")
    check("a resize reaches Linux", t.expect(r"30 77"), repr(t.seen[-600:]))
    t.send("exit 5\r")
    check("the shell's exit code comes back", t.code() == 5)

    ports()
    watched()
    docker()
    kubernetes()
    cluster()
    memory()
    out_of_memory()
    disk_full()
    starts_at_once()
    login_shell()
    power()
    updates()
    old_machine()
    handles()

    code, _, err = vm("rm", VM, stdin=b"n\n")
    check("rm asks first", code == 1 and os.path.isdir(f"{DATA}/machines/{VM}"), err)
    code, _, err = vm("rm", VM, "--yes")
    check("rm deletes the machine", code == 0 and qemus() == before and not os.path.exists(f"{DATA}/machines/{VM}"), err)
    forgotten = f"vm-{VM}" not in read(f"{DATA}/ssh_config") + read(f"{HOME}/.config/vm/known_hosts")
    check("nothing is left running, ssh forgets the machine", not tasks("vm-e2e.exe") and forgotten, tasks("vm-e2e.exe"))


def handles():
    """QEMU keeps 4 for every "vm ls", so many of them look like the jump that the watcher is there for."""
    vm("start", VM)
    before = len(watch.jumps(HANDLES))
    for _ in range(30):  # the watcher leaves out the first minute of a machine
        at_once(10, "ls")
        time.sleep(3)
        if found := watch.jumps(HANDLES)[before:]:
            break
    provoked.extend(found)
    check("a jump of QEMU's handles is noticed, with what they are", found and "socket" in found[0], found)


def prepare(everything):
    if everything:
        if os.path.exists(f"{DATA}/machines/{VM}/vm.json"):
            vm("cluster", "lot", "rm", "--yes")
            vm("rm", VM, "--yes")
        for old in [".local/share/vm/machines", "shared", "init", ".ssh"] + [os.path.relpath(path, HOME) for path in glob.glob(f"{DATA}/qemu-*/")]:
            shutil.rmtree(f"{HOME}/{old}", ignore_errors=True)
        if os.path.exists(f"{HOME}/{QEMU}"):
            os.remove(f"{HOME}/{QEMU}")
    elif os.path.exists(f"{DATA}/machines/{VM}/vm.json"):
        vm("stop", VM)
    os.makedirs(HOME, exist_ok=True)
    if os.path.exists(HANDLES):
        os.remove(HANDLES)
    if os.path.exists(f"{HOME}/.config/vm/settings.json"):
        os.remove(f"{HOME}/.config/vm/settings.json")
    shutil.copy(sys.argv[1], EXE)
    if not everything:
        shutil.copy(f"{os.path.dirname(sys.argv[1])}/{QEMU}", HOME)
        vm("update", "off")


T0 = time.time()
parts = sys.argv[2:]
prepare(not parts)
watcher = watch.start(HANDLES)
try:
    if not parts:
        main()
    elif parts[0] in SYSTEMS:
        for name in parts:
            system(name)
    elif vm("start", VM)[0] == 0 or vm("new", VM, "--user", USER)[0] == 0:
        for part in parts:
            globals()[part]()
finally:
    if not parts and os.path.exists(f"{DATA}/machines/{VM}/vm.json"):
        vm("cluster", "lot", "rm", "--yes")
        vm("rm", VM, "--yes")
    watch.stop(watcher)
unexpected = [jump for jump in watch.jumps(HANDLES) if jump not in provoked]
check("QEMU's handles did not jump", not unexpected, "\n     ".join(unexpected))
print(f"{len(failed)} failed: {failed}" if failed else "all passed")
sys.exit(bool(failed))
