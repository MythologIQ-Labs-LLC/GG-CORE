"""External host-load sampler for #184. DIAGNOSTIC input only; it qualifies nothing.

Usage: python -I host_load_sampler.py

A separate process that is idle (blocked on stdin) while the harness measures. It prints
``ready`` and then answers each ASCII stdin line with exactly one JSON line:
  add ROLE PID   register a process by role and keep a query handle, so a process that
                 has exited by the next snapshot (the stop observer) still reads
  snap           whole-OS-instance CPU counters (GetSystemTimes, which includes processes
                 a non-elevated caller cannot open) and each registered process counter
  quit           exit (end of input does the same)
The sampler registers itself as role ``sampler``. Snapshots are raw 100 ns counters.
``external_load`` derives a percentage for a caller-named set of excluded roles; this module
names no default set, because which processes count as the workload is an owner decision.
Inside a VM the counters describe the guest only, never the hypervisor host.
"""
import ctypes
import json
import os
import re
import sys

ROLE = re.compile(rb"[A-Za-z0-9:_.-]{1,96}")
PID = re.compile(rb"[0-9]{1,10}")
UTF8_BOM = b"\xef\xbb\xbf"
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
STILL_ACTIVE = 259
MAX_TARGETS = 4096
SYSTEM_FIELDS = ("idleTicks", "kernelTicks", "userTicks")


def natural(value):
    return type(value) is int and 0 <= value < 2**63


def parse_command(raw):
    """One stdin line (bytes) as ("snap",), ("quit",) or ("add", role, pid); else None."""
    if raw.startswith(UTF8_BOM):
        raw = raw[len(UTF8_BOM):]
    parts = raw.removesuffix(b"\n").removesuffix(b"\r").split(b" ")
    if parts in ([b"snap"], [b"quit"]):
        return (parts[0].decode("ascii"),)
    if len(parts) == 3 and parts[0] == b"add" and ROLE.fullmatch(parts[1]) and PID.fullmatch(parts[2]):
        return ("add", parts[1].decode("ascii"), int(parts[2]))
    return None


def _system_delta(begin, end, reasons):
    try:
        first, last = begin["system"], end["system"]
        if not all(natural(s[f]) for s in (first, last) for f in SYSTEM_FIELDS):
            raise TypeError
    except (KeyError, TypeError):
        reasons.append("system counters missing or malformed")
        return None, None
    idle, kernel, user = (last[f] - first[f] for f in SYSTEM_FIELDS)
    # GetSystemTimes kernel time includes idle time; no component may regress.
    total = kernel + user
    if total <= 0 or min(idle, kernel, user) < 0 or idle > kernel:
        reasons.append("system counters did not advance consistently")
        return None, None
    return total, total - idle


def _processes(snapshot):
    rows = snapshot.get("processes")
    if not isinstance(rows, list) or not all(isinstance(p, dict) for p in rows):
        raise TypeError
    out, pids = {}, set()
    for p in rows:
        role, pid = p.get("role"), p.get("pid")
        if (not isinstance(role, str) or not re.fullmatch(r"[A-Za-z0-9:_.-]{1,96}", role)
                or not natural(pid) or pid in pids):
            raise TypeError
        pids.add(pid)
        out[(role, pid)] = p.get("cpuTicks")
    return out


def _excluded_ticks(begin, end, exclude, require, reasons):
    try:
        first, last = _processes(begin), _processes(end)
    except (AttributeError, TypeError):
        reasons.append("process counters missing or malformed")
        return None
    before_roles = {pid: role for role, pid in first}
    after_roles = {pid: role for role, pid in last}
    if any(after_roles[pid] != role for pid, role in before_roles.items() if pid in after_roles):
        reasons.append("process identity changed roles across snapshots")
    for role in require:
        before = {pid for r, pid in first if r == role}
        after = {pid for r, pid in last if r == role}
        if len(before) != 1 or before != after:
            reasons.append(f"required role {role} not sampled consistently")
    total = 0
    for key in sorted(k for k in set(first) | set(last) if k[0] in exclude):
        # A process registered after the first snapshot counts its whole CPU.
        before, after = first.get(key, 0), last.get(key)
        if not natural(before) or not natural(after) or after < before:
            reasons.append(f"{key[0]} counter unavailable or regressed")
            continue
        total += after - before
    return total


def external_load(begin, end, exclude, require=()):
    """CPU used by everything except ``exclude`` roles, as a percentage of capacity.

    Returns a dict with ``pct`` (None when the sample cannot support a figure), the raw tick
    components and ``reasons``. ``pct`` is not clamped: a negative value is accounting
    residue between system and process counters and is left for the caller to judge.
    """
    reasons = []
    if not isinstance(begin, dict) or not isinstance(end, dict):
        return {"pct": None, "reasons": ["snapshot missing"]}
    total, busy = _system_delta(begin, end, reasons)
    excluded = _excluded_ticks(begin, end, set(exclude), require, reasons)
    out = {"pct": None, "totalTicks": total, "busyTicks": busy, "excludedTicks": excluded,
           "excluded": sorted(exclude), "reasons": reasons}
    if not reasons:
        # Do not round before a consumer compares a contention threshold.
        out["pct"] = 100.0 * (busy - excluded) / total
    return out


def _kernel32():
    from ctypes import wintypes
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.OpenProcess.restype = wintypes.HANDLE
    k32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    k32.GetCurrentProcess.restype = wintypes.HANDLE
    k32.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(ctypes.c_uint64)] * 4
    k32.GetSystemTimes.argtypes = [ctypes.POINTER(ctypes.c_uint64)] * 3
    k32.GetExitCodeProcess.argtypes = [wintypes.HANDLE, ctypes.POINTER(ctypes.c_uint32)]
    return k32


def _process(k32, role, pid, handle):
    times = [ctypes.c_uint64() for _ in range(4)]
    ok = k32.GetProcessTimes(handle, *[ctypes.byref(t) for t in times])
    code = ctypes.c_uint32()
    alive = bool(k32.GetExitCodeProcess(handle, ctypes.byref(code))) and code.value == STILL_ACTIVE
    return {"role": role, "pid": pid, "alive": alive,
            "cpuTicks": times[2].value + times[3].value if ok else None}


def snapshot(k32, targets):
    qpc, frequency = ctypes.c_int64(), ctypes.c_int64()
    idle, kernel, user = (ctypes.c_uint64() for _ in range(3))
    k32.QueryPerformanceFrequency(ctypes.byref(frequency))
    k32.QueryPerformanceCounter(ctypes.byref(qpc))
    if not k32.GetSystemTimes(ctypes.byref(idle), ctypes.byref(kernel), ctypes.byref(user)):
        return {"error": "system counters unavailable"}
    return {"qpc": qpc.value, "qpcFrequency": frequency.value, "logicalCpus": os.cpu_count(),
            "system": {"idleTicks": idle.value, "kernelTicks": kernel.value,
                       "userTicks": user.value},
            "processes": [_process(k32, *target) for target in targets]}


def add_target(k32, targets, role, pid):
    if len(targets) >= MAX_TARGETS:
        return {"error": "too many targets"}
    if any(known == pid for _, known, _ in targets):
        return {"error": "process already registered"}
    handle = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, pid)
    if not handle:
        return {"error": "process not opened"}
    targets.append((role, pid, handle))
    return {"added": role, "pid": pid}


def main():
    k32 = _kernel32()
    targets = [("sampler", os.getpid(), k32.GetCurrentProcess())]
    print("ready", flush=True)
    for raw in iter(sys.stdin.buffer.readline, b""):
        command = parse_command(raw)
        if command == ("quit",):
            break
        if command is None:
            reply = {"error": "command unreadable"}
        elif command[0] == "add":
            reply = add_target(k32, targets, command[1], command[2])
        else:
            reply = snapshot(k32, targets)
        print(json.dumps(reply), flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
