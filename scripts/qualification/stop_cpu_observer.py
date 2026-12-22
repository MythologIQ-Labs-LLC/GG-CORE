"""Separately timed stop CPU observer for #184 R3. DIAGNOSTIC only.

Usage: python -I stop_cpu_observer.py PID

A separate process, armed before the cancel: it opens the daemon with query-only access,
prints ``ready``, reads one target QueryPerformanceCounter tick from stdin (the harness then
sends the cancel at that tick on the same clock), and reads the daemon's CPU counter at the
target and at target + 300 ms. Each read is bracketed by QPC. A read that starts more than
2 ms from its target or spans more than 2 ms, a counter regression, or an unopened process
makes the observation INVALID. No interpolation. Prints one JSON line and exits.
"""
import ctypes
import json
import sys
import time

WINDOW_MS = 300
TOLERANCE_MS = 2.0
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000


def classify(begin, end, frequency, window_ms=WINDOW_MS, tolerance_ms=TOLERANCE_MS):
    """Validity of a fixed-window observation; returns (valid, reasons)."""
    reasons = []
    if end["targetQpc"] - begin["targetQpc"] != round(frequency * window_ms / 1000):
        reasons.append("targets are not one window apart")
    for name, read in (("begin", begin), ("end", end)):
        offset = (read["beforeQpc"] - read["targetQpc"]) * 1000 / frequency
        span = (read["afterQpc"] - read["beforeQpc"]) * 1000 / frequency
        if abs(offset) > tolerance_ms:
            reasons.append(f"{name} read {offset:.3f} ms from target")
        if span < 0 or span > tolerance_ms:
            reasons.append(f"{name} read spans {span:.3f} ms")
        if read["cpuTicks"] is None:
            reasons.append(f"{name} counter unavailable")
    if not reasons and end["cpuTicks"] < begin["cpuTicks"]:
        reasons.append("counter regressed")
    return not reasons, reasons


def observation(begin, end, frequency, quantum):
    valid, reasons = classify(begin, end, frequency)
    to_ms = lambda r: round((r["beforeQpc"] - r["targetQpc"]) * 1000 / frequency, 3)
    return {"classification": "DIAGNOSTIC_FIXED_WINDOW" if valid else "INVALID",
            "valid": valid, "reasons": reasons, "windowMs": WINDOW_MS, "qpcFrequency": frequency,
            "begin": begin, "end": end, "beginOffsetMs": to_ms(begin), "endOffsetMs": to_ms(end),
            "cpuTicks": end["cpuTicks"] - begin["cpuTicks"] if valid else None,
            "counterQuantumTicks": quantum}


def _kernel32():
    from ctypes import wintypes
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.OpenProcess.restype = wintypes.HANDLE
    k32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    k32.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(ctypes.c_uint64)] * 4
    return k32


def _qpc(k32):
    value = ctypes.c_int64()
    k32.QueryPerformanceCounter(ctypes.byref(value))
    return value.value


def _cpu(k32, handle):
    times = [ctypes.c_uint64() for _ in range(4)]
    if not k32.GetProcessTimes(handle, *[ctypes.byref(t) for t in times]):
        return None
    return times[2].value + times[3].value  # kernel + user, 100 ns ticks


def calibrate(k32):
    """Measure GetProcessTimes increments on the busy observer before ready."""
    k32.GetCurrentProcess.restype = ctypes.c_void_p
    handle = k32.GetCurrentProcess()
    readings = []
    until = time.monotonic() + 0.25
    while len(readings) < 9 and time.monotonic() < until:
        value = _cpu(k32, handle)
        if value is None or (readings and value < readings[-1]):
            return [], None
        if not readings or value != readings[-1]:
            readings.append(value)
    steps = [b - a for a, b in zip(readings, readings[1:])]
    return readings, min(steps) if len(steps) >= 3 else None


def _read(k32, handle, target, frequency):
    while True:
        left = (target - _qpc(k32)) / frequency
        if left <= 0:
            break
        if left > 0.004:
            time.sleep(left - 0.003)
    before = _qpc(k32)
    ticks = _cpu(k32, handle)
    return {"targetQpc": target, "beforeQpc": before, "afterQpc": _qpc(k32), "cpuTicks": ticks}


def main():
    k32 = _kernel32()
    handle = k32.OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, False, int(sys.argv[1]))
    if not handle:
        print(json.dumps({"classification": "INVALID", "valid": False,
                          "reasons": ["process not opened"]}), flush=True)
        return 1
    frequency = ctypes.c_int64()
    k32.QueryPerformanceFrequency(ctypes.byref(frequency))
    readings, quantum = calibrate(k32)
    print("ready", flush=True)
    target = int(sys.stdin.readline())
    begin = _read(k32, handle, target, frequency.value)
    end = _read(k32, handle, target + round(frequency.value * WINDOW_MS / 1000), frequency.value)
    result = observation(begin, end, frequency.value, quantum)
    result["counterSamplesTicks"] = readings
    print(json.dumps(result), flush=True)
    k32.CloseHandle(handle)
    return 0


if __name__ == "__main__":
    sys.exit(main())
