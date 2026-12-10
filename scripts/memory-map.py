"""Where a process's memory is: python scripts/memory-map.py <pid> [--modules] [--regions N] [--heaps]

Only reads: VirtualQueryEx, QueryWorkingSetEx, Toolhelp and process counters, all documented on
Microsoft Learn. Private bytes are what counts (docs/measurements/2026-12-10-ram.md): what no
other process shares and Windows has to keep room for.
"""
import ctypes as c
import ctypes.wintypes as w
import os
import sys
from collections import defaultdict

k = c.WinDLL("kernel32", use_last_error=True)
ps = c.WinDLL("psapi", use_last_error=True)
u = c.WinDLL("user32", use_last_error=True)


class MBI(c.Structure):
    _fields_ = [("Base", c.c_ulonglong), ("AllocBase", c.c_ulonglong), ("AllocProtect", w.DWORD),
                ("Partition", w.WORD), ("pad", w.WORD), ("Size", c.c_ulonglong), ("State", w.DWORD),
                ("Protect", w.DWORD), ("Type", w.DWORD), ("pad2", w.DWORD)]


class PMC(c.Structure):
    _fields_ = [("cb", w.DWORD), ("Faults", w.DWORD)] + [(n, c.c_size_t) for n in (
        "PeakWS", "WS", "PeakPaged", "Paged", "PeakNon", "NonPaged", "Pagefile", "PeakPagefile",
        "Private")]


class HEAPLIST(c.Structure):
    _fields_ = [("dwSize", c.c_size_t), ("pid", w.DWORD), ("id", c.c_size_t), ("flags", w.DWORD)]


class HEAPENTRY(c.Structure):
    _fields_ = [("dwSize", c.c_size_t), ("handle", w.HANDLE), ("addr", c.c_size_t),
                ("size", c.c_size_t), ("flags", w.DWORD), ("lock", w.DWORD), ("res", w.DWORD),
                ("pid", w.DWORD), ("heap", c.c_size_t)]


for f, r, a in [
    (k.OpenProcess, w.HANDLE, [w.DWORD, w.BOOL, w.DWORD]),
    (k.VirtualQueryEx, c.c_size_t, [w.HANDLE, c.c_void_p, c.POINTER(MBI), c.c_size_t]),
    (ps.GetMappedFileNameW, w.DWORD, [w.HANDLE, c.c_void_p, w.LPWSTR, w.DWORD]),
    (ps.QueryWorkingSetEx, w.BOOL, [w.HANDLE, c.c_void_p, w.DWORD]),
    (ps.GetProcessMemoryInfo, w.BOOL, [w.HANDLE, c.POINTER(PMC), w.DWORD]),
    (u.GetGuiResources, w.DWORD, [w.HANDLE, w.DWORD]),
    (k.CreateToolhelp32Snapshot, w.HANDLE, [w.DWORD, w.DWORD]),
    (k.Heap32ListFirst, w.BOOL, [w.HANDLE, c.POINTER(HEAPLIST)]),
    (k.Heap32ListNext, w.BOOL, [w.HANDLE, c.POINTER(HEAPLIST)]),
    (k.Heap32First, w.BOOL, [c.POINTER(HEAPENTRY), w.DWORD, c.c_size_t]),
    (k.Heap32Next, w.BOOL, [c.POINTER(HEAPENTRY)]),
    (k.CloseHandle, w.BOOL, [w.HANDLE]),
    (k.GetProcessHandleCount, w.BOOL, [w.HANDLE, c.POINTER(w.DWORD)]),
    (k.QueryProcessCycleTime, w.BOOL, [w.HANDLE, c.POINTER(c.c_ulonglong)]),
]:
    f.restype, f.argtypes = r, a

MB = 1 << 20
FREE, RESERVE, COMMIT = 0x10000, 0x2000, 0x1000
PRIVATE, MAPPED, IMAGE = 0x20000, 0x40000, 0x1000000
GUARD = 0x100


def regions(h):
    m, at = MBI(), 0
    while k.VirtualQueryEx(h, at, c.byref(m), c.sizeof(m)):
        if m.State != FREE:
            yield (m.Base, m.Size, m.AllocBase, m.State, m.Protect, m.Type)
        at = m.Base + m.Size
        if at >= 1 << 47:
            break


def resident(h, base, size):
    """Bytes of it in the working set: (private, shared)."""
    n = size // 4096
    arr = (c.c_ulonglong * (2 * n))()
    for i in range(n):
        arr[2 * i] = base + 4096 * i
    if not ps.QueryWorkingSetEx(h, arr, c.sizeof(arr)):
        return 0, 0
    p = s = 0
    for i in range(n):
        v = arr[2 * i + 1]
        if v & 1:
            if v >> 15 & 1:
                s += 4096
            else:
                p += 4096
    return p, s


def heap_list(pid):
    s = k.CreateToolhelp32Snapshot(1, pid)
    l = HEAPLIST(dwSize=c.sizeof(HEAPLIST))
    ok = k.Heap32ListFirst(s, c.byref(l))
    out = []
    while ok:
        out.append((l.id, l.flags))
        ok = k.Heap32ListNext(s, c.byref(l))
    k.CloseHandle(s)
    return out


def look(pid):
    h = k.OpenProcess(0x1000 | 0x400 | 0x10, False, pid)
    if not h:
        raise SystemExit(f"process {pid}: error {c.get_last_error()}")
    rs = list(regions(h))
    allocs = defaultdict(list)
    for r in rs:
        allocs[r[2]].append(r)
    heaps = dict(heap_list(pid)) if "--heaps" in sys.argv else {}
    kinds = defaultdict(lambda: [0, 0, 0, 0, 0])  # count, committed, private res., shared res., reserved
    modules, big = {}, []
    for base, parts in allocs.items():
        ty = parts[0][5]
        commit = sum(p[1] for p in parts if p[3] == COMMIT)
        res = sum(p[1] for p in parts)
        prv = shr = 0
        for p in parts:
            if p[3] == COMMIT and not p[4] & GUARD:
                a, b = resident(h, p[0], p[1])
                prv, shr = prv + a, shr + b
        name = ""
        if ty == IMAGE:
            kind = "image"
        elif ty == MAPPED:
            b = c.create_unicode_buffer(1024)
            n = ps.GetMappedFileNameW(h, base, b, 1024)
            name = b.value if n else ""
            kind = "mapped file" if n else "shared memory"
            # Copy-on-write or section-backed by the page file.
        else:
            if any(p[3] == COMMIT and p[4] & GUARD for p in parts) and res >= 64 * 1024:
                kind = "stack"
            elif base in heaps:
                kind = "heap"
            elif any(p[3] == COMMIT and p[4] & 0xF0 for p in parts):
                kind = "private, code"
            elif res >= MB and len(parts) > 1 or (res, commit) == (res, res) and False:
                kind = "private, segment"
            else:
                kind = "private, other"
        if ty == IMAGE:
            b = c.create_unicode_buffer(1024)
            ps.GetMappedFileNameW(h, base, b, 1024)
            name = os.path.basename(b.value)
            # Written pages are the private ones.
            can = sum(p[1] for p in parts if p[3] == COMMIT and p[4] & 0xCC)
            modules[base] = (name, res, prv, shr, can)
        e = kinds[kind]
        e[0] += 1
        e[1] += commit
        e[2] += prv
        e[3] += shr
        e[4] += res
        big.append((commit, prv, res, kind, base, name))
    pmc = PMC(cb=c.sizeof(PMC))
    ps.GetProcessMemoryInfo(h, c.byref(pmc), pmc.cb)
    hc = w.DWORD()
    k.GetProcessHandleCount(h, c.byref(hc))
    cyc = c.c_ulonglong()
    k.QueryProcessCycleTime(h, c.byref(cyc))
    return dict(pid=pid, kinds=kinds, modules=modules, big=big, pmc=pmc, heaps=heaps,
                handles=hc.value, gdi=u.GetGuiResources(h, 0), user=u.GetGuiResources(h, 1),
                handle=h, cycles=cyc.value)


def show(d, args):
    p = d["pmc"]
    print(f"process {d['pid']}: {p.Private/MB:.1f} MB private, {p.WS/MB:.1f} MB working set "
          f"({p.PeakWS/MB:.1f} at most), {p.PeakPagefile/MB:.1f} MB private at most, "
          f"{d['handles']} handles, {d['gdi']} GDI, {d['user']} USER objects, "
          f"{len(d['modules'])} modules, pool {p.Paged/1024:.0f}+{p.NonPaged/1024:.0f} KB")
    print(f"{'':18}{'count':>6}{'committed':>11}{'in memory':>11}{'shared':>9}{'reserved':>10}")
    for kind, e in sorted(d["kinds"].items(), key=lambda x: -x[1][1]):
        print(f"{kind:18}{e[0]:6}{e[1]/MB:11.2f}{e[2]/MB:11.2f}{e[3]/MB:9.2f}{e[4]/MB:10.1f}")
    if "--modules" in args:
        print("modules: KB that can be written (private), KB written and in memory, shared KB in memory")
        print(f"  {'all':40}{sum(m[4] for m in d['modules'].values())//1024:7}")
        for n, r, a, b, can in sorted(d["modules"].values(), key=lambda x: -x[4]):
            print(f"  {n:40}{can//1024:7}{a//1024:7}{b//1024:8}")
    if "--regions" in args:
        n = int(args[args.index("--regions") + 1])
        print("largest allocations: committed KB, private in memory KB, reserved KB")
        for cm, pr, rs, kind, base, name in sorted((b for b in d["big"] if b[3] != "image"), reverse=True)[:n]:
            print(f"  {base:016x} {cm//1024:8}{pr//1024:8}{rs//1024:8} {kind} {name}")
    if "--heaps" in args:
        for hid, fl in d["heaps"].items():
            e = HEAPENTRY(dwSize=c.sizeof(HEAPENTRY))
            ok = k.Heap32First(c.byref(e), d["pid"], hid)
            used = free = nu = 0
            sizes = defaultdict(int)
            while ok:
                if e.flags & 2:
                    free += e.size
                else:
                    used += e.size
                    nu += 1
                    sizes[e.size] += 1
                ok = k.Heap32Next(c.byref(e))
            top = sorted(sizes.items(), key=lambda x: -x[0] * x[1])[:14]
            print(f"heap {hid:x} flags {fl}: {nu} blocks, {used/MB:.2f} MB used, {free/MB:.2f} free; "
                  + ", ".join(f"{n}x{s}" for s, n in top))


if __name__ == "__main__":
    for a in sys.argv[1:]:
        if a.isdigit():
            show(look(int(a)), sys.argv[2:])
            if "--regions" not in sys.argv:
                continue
            break
