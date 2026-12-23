"""Collector-side GPU prerequisites for the native adaptive DEV-RUN (#50, #137).

The GPU-layers parameter, a per-process VRAM sampler and a process CPU clock. Each probe
is injectable so tests never start nvidia-smi or PowerShell. A value that could not be
measured is recorded as unavailable with a reason, never as zero.

On Windows the sampler reads the 'GPU Process Memory' counters, as qwen4_process.py does:
under WDDM nvidia-smi reports per-process memory as N/A (recorded on the reference
workstation, #289), so an nvidia-smi series there could never pass `vram_observed`."""
import os
import queue
import subprocess
import threading
import time

LAYERS_VAR = "GG_ADAPTIVE_GPU_LAYERS"
MAX_LAYERS = 2147483647  # The daemon's own bound for GG_CORE_N_GPU_LAYERS.
QUERY = ["nvidia-smi", "--query-compute-apps=pid,used_memory", "--format=csv,noheader,nounits"]


def gpu_layers(environ=None):
    """Layer offload count for every daemon of the run. Default 0 (CPU), as before."""
    raw = (os.environ if environ is None else environ).get(LAYERS_VAR, "0")
    if not (raw.isascii() and raw.isdecimal()) or int(raw) > MAX_LAYERS:
        raise ValueError(f"{LAYERS_VAR} must be a decimal integer in 0..={MAX_LAYERS}")
    return int(raw)


def protocol(count, layers):
    """Pinned execution-protocol text. Unchanged for a CPU run, so its digest is too."""
    base = f"2x{count} unary prompts verbatim, temperature 0, max_tokens 16, GG_CORE_MAX_CONCURRENT=1, "
    return base + ("CPU" if layers == 0 else f"GG_CORE_N_GPU_LAYERS={layers}")


def run_query(args, timeout=5):
    done = subprocess.run(args, capture_output=True, timeout=timeout)
    return done.returncode, done.stdout.decode("utf-8", "replace")


def unavailable(reason):
    return {"t_ms": int(time.time() * 1000), "available": False, "used_mib": None, "reason": reason}


def used_mib(text, pid):
    """Sum of the rows for `pid` (one per device), or the reason there is no number."""
    total = None
    for line in text.splitlines():
        cells = [c.strip() for c in line.split(",")]
        if len(cells) != 2 or not cells[0].isdecimal():
            if line.strip():
                return None, "unparseable"
            continue
        if int(cells[0]) != pid:
            continue
        if not (cells[1].isascii() and cells[1].isdecimal()):
            return None, "memory_not_reported"
        total = (total or 0) + int(cells[1])
    return (total, None) if total is not None else (None, "process_not_listed")


def vram_sample(pid, run=run_query):
    """One per-process VRAM reading for `pid`."""
    try:
        code, text = run(QUERY)
    except (OSError, subprocess.SubprocessError):
        return unavailable("nvidia_smi_not_run")
    if code != 0:
        return unavailable("nvidia_smi_failed")
    value, reason = used_mib(text, pid)
    if reason:
        return unavailable(reason)
    return {"t_ms": int(time.time() * 1000), "available": True, "used_mib": value, "reason": None}


def counter_command(pid):
    """One PowerShell process printing `instances,bytes` for `pid`, about once a second.

    One process, not one per sample: starting PowerShell and Get-Counter each time would
    leave gaps longer than the report accepts around a switch. No `-f` inside the call:
    PowerShell would read its comma as a second method argument."""
    script = ("$ErrorActionPreference='Stop'; while ($true) { $n=0; $t=0; try { "
              "foreach ($s in (Get-Counter '\\GPU Process Memory(*)\\Dedicated Usage').CounterSamples) "
              f"{{ if ($s.InstanceName -like 'pid_{int(pid)}_*') {{ $t += $s.CookedValue; $n++ }} }}; "
              "[Console]::Out.WriteLine([string]$n + ',' + [string][int64]$t) } "
              "catch { [Console]::Out.WriteLine('error'); Start-Sleep -Milliseconds 200 } }")
    return ["powershell", "-NoProfile", "-NonInteractive", "-Command", script]


def counter_value(line):
    """(MiB, None) for one counter line, or (None, reason)."""
    cells = line.strip().split(",")
    if cells == ["error"]:
        return None, "counter_read_failed"
    if len(cells) != 2 or not all(c.isascii() and c.isdecimal() for c in cells):
        return None, "unparseable"
    return (int(cells[1]) >> 20, None) if int(cells[0]) else (None, "process_not_listed")


class CounterSampler:
    """Reads the counter stream; each reading keeps the time its line arrived."""

    def __init__(self, pid, command=counter_command, timeout=10):
        self.timeout, self.lines, self.proc = timeout, queue.Queue(), None
        self.query = "GPU Process Memory(*)\\Dedicated Usage"
        try:
            self.proc = subprocess.Popen(command(pid), stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                                         stderr=subprocess.DEVNULL)
        except OSError:
            return
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def _read(self):
        for raw in self.proc.stdout:
            self.lines.put((int(time.time() * 1000), raw.decode("utf-8", "replace")))
        self.lines.put(None)

    def __call__(self, pid):
        if self.proc is None:
            return unavailable("counter_not_run")
        try:
            item = self.lines.get(timeout=self.timeout)
        except queue.Empty:
            return unavailable("counter_timeout")
        if item is None:
            self.lines.put(None)  # Stay ended; every later sample records the gap.
            return unavailable("counter_stopped")
        value, reason = counter_value(item[1])
        return {"t_ms": item[0], "available": reason is None, "used_mib": value, "reason": reason}

    def close(self):
        if self.proc is not None:
            self.proc.kill()
            self.proc.wait()
            self.reader.join(timeout=5)
            if not self.reader.is_alive():
                self.proc.stdout.close()  # Closing under a blocked read would deadlock.


class VramPoller(threading.Thread):
    """Samples beside the status poller and stops on the same event."""

    def __init__(self, pid, halt, sample=vram_sample, interval=0.5):
        super().__init__(daemon=True)
        self.pid, self.halt, self.sample, self.interval, self.samples = pid, halt, sample, interval, []

    def run(self):
        while not self.halt.is_set():
            try:
                self.samples.append(self.sample(self.pid))
            except Exception:  # A sampler fault is a recorded gap, not a dead thread.
                self.samples.append(unavailable("sampler_error"))
            self.halt.wait(self.interval)


def default_sample(pid):
    return CounterSampler(pid) if os.name == "nt" else vram_sample


def start_vram(pid, halt, layers, sample=None):
    """A running poller for a GPU run; None for a CPU run, which is not sampled."""
    if layers == 0:
        return None
    sample = sample or default_sample(pid)
    poller = VramPoller(pid, halt, sample)
    poller.start()
    return poller


def vram_receipt(poller):
    if poller is None:
        return {"status": "not_sampled", "reason": "n_gpu_layers=0", "samples": []}
    poller.join(timeout=30)
    getattr(poller.sample, "close", lambda: None)()
    return {"status": "sampled", "query": getattr(poller.sample, "query", " ".join(QUERY)), "pid": poller.pid,
            "samples": list(poller.samples)}


def process_cpu_ms(pid):
    """Kernel plus user CPU time the process has used so far, in ms; None when unreadable."""
    if os.name != "nt":
        return None
    import ctypes
    from ctypes import wintypes
    kernel = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel.OpenProcess.restype = wintypes.HANDLE
    kernel.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
    kernel.GetProcessTimes.argtypes = [wintypes.HANDLE] + [ctypes.POINTER(wintypes.FILETIME)] * 4
    kernel.CloseHandle.argtypes = [wintypes.HANDLE]
    handle = kernel.OpenProcess(0x1000, False, pid)  # PROCESS_QUERY_LIMITED_INFORMATION
    if not handle:
        return None
    try:
        times = [wintypes.FILETIME() for _ in range(4)]
        if not kernel.GetProcessTimes(handle, *(ctypes.byref(t) for t in times)):
            return None
        return sum((t.dwHighDateTime << 32) | t.dwLowDateTime for t in times[2:]) // 10000
    finally:
        kernel.CloseHandle(handle)


def token_counts(body):
    """Usage from the CLI's `infer --json` reply. An absent count stays None."""
    def count(key):
        value = (body or {}).get(key)
        return value if type(value) is int and value >= 0 else None
    return {"prompt": count("prompt_tokens"), "completion": count("completion_tokens"),
            "generated": count("tokens_generated")}


def cpu_delta(before, after):
    return after - before if type(before) is int and type(after) is int and after >= before else None
