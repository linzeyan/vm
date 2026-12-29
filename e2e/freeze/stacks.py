# /// script
# dependencies = ["minidump", "pefile"]
# ///
"""Shows what the threads in the dumps of freeze.exe were doing: uv run stacks.py FILE.dmp...

There are no symbols, so every address gets the name of the nearest exported function before it: names of
Windows are right, names inside qemu-system-x86_64.exe say nothing. Runs in WSL on the computer of the dump.
"""

import bisect, os, struct, sys
import pefile
from minidump.minidumpfile import MinidumpFile

cache = {}
def exports(path):
    if path not in cache:
        local = "/mnt/" + path[0].lower() + path[2:].replace("\\", "/")
        names, code = [], []
        try:
            pe = pefile.PE(local, fast_load=True)
            pe.parse_data_directories(directories=[pefile.DIRECTORY_ENTRY["IMAGE_DIRECTORY_ENTRY_EXPORT"]])
            names = sorted((e.address, (e.name or b"#%d" % e.ordinal).decode()) for e in getattr(pe, "DIRECTORY_ENTRY_EXPORT", type("", (), {"symbols": []})).symbols)
            code = [(s.VirtualAddress, s.VirtualAddress + s.Misc_VirtualSize) for s in pe.sections if s.Characteristics & 0x20000000]
        except Exception as e:
            print("?", path, e, file=sys.stderr)
        cache[path] = names, code
    return cache[path]

for file in sys.argv[1:]:
    d = MinidumpFile.parse(file)
    mods = sorted((m.baseaddress, m.baseaddress + m.size, m.name) for m in d.modules.modules)
    def name(a):
        i = bisect.bisect(mods, (a, float("inf"), "")) - 1
        if i < 0 or a >= mods[i][1]: return None
        base, _, path = mods[i]
        rva = a - base
        names, code = exports(path)
        if code and not any(b <= rva < e for b, e in code): return None
        j = bisect.bisect(names, (rva, "\uffff")) - 1
        short = os.path.basename(path.replace("\\", "/"))
        return f"{short}!{names[j][1]}+{rva - names[j][0]:x}" if j >= 0 else f"{short}+{rva:x}"
    print("=====", os.path.basename(file), len(d.threads.threads), "threads")
    raw = open(file, "rb").read()
    groups = {}
    for n, t in enumerate(d.threads.threads):
        c = t.ContextObject
        s = t.Stack
        data = raw[s.MemoryLocation.Rva:s.MemoryLocation.Rva + s.MemoryLocation.DataSize]
        frames = [name(c.Rip) or hex(c.Rip)]
        for off in range(max(0, c.Rsp - s.StartOfMemoryRange) & ~7, len(data) - 7, 8):
            f = name(struct.unpack_from("<Q", data, off)[0])
            if f: frames.append(f)
        groups.setdefault(tuple(frames[:26]), []).append((n, t.ThreadId))
    for frames, ids in sorted(groups.items(), key=lambda g: g[1][0]):
        print(f"--- {len(ids)} x, first is thread {ids[0]}")
        print("   " + "\n   ".join(frames))
