"""GPU and daemon-process telemetry for the Qwen4 journey (split from qwen4_steps.py)."""

import subprocess
import time


def gpu_used_mib():
    out = subprocess.run(["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"],
                         capture_output=True, text=True, timeout=30, check=False)
    return int(out.stdout.split()[0]) if out.returncode == 0 and out.stdout.strip() else None


def gpu_process_mib(pid, attempts=3):
    """Dedicated GPU memory of one process from Windows' 'GPU Process Memory' counters.

    nvidia-smi reports per-process memory as N/A under WDDM, and its device total
    includes every desktop application. None when the counter has no instance for
    the pid or cannot be read after a few attempts (one 20-cycle endurance run lost
    a single reading); callers then fall back to the device total.
    """
    if type(pid) is not int or pid <= 0:
        return None
    for attempt in range(attempts):
        if attempt:
            time.sleep(1)
        value = _gpu_process_once(pid)
        if value is not None:
            return value
    return None


def _gpu_process_once(pid):
    command = ("$ErrorActionPreference='Stop'; $t=0; $n=0; "
               "foreach ($s in (Get-Counter '\\GPU Process Memory(*)\\Dedicated Usage').CounterSamples) "
               f"{{ if ($s.InstanceName -like 'pid_{pid}_*') {{ $t += $s.CookedValue; $n++ }} }}; "
               "'{0},{1}' -f $n, [int64]$t")
    try:
        out = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", command],
                             capture_output=True, text=True, timeout=60, check=False)
        if out.returncode:
            return None
        count, total = map(int, out.stdout.strip().split(","))
        return total >> 20 if count > 0 and total >= 0 else None
    except (OSError, ValueError, subprocess.SubprocessError):
        return None


def process_sample(pid):
    """Read one daemon's counters without logging process names or command lines."""
    if type(pid) is not int or pid <= 0:
        return None
    command = (f"$ErrorActionPreference='Stop'; $p=Get-Process -Id {pid}; "
               "$p.Refresh(); @($p.StartTime.ToUniversalTime().Ticks, "
               "$p.TotalProcessorTime.Ticks, $p.WorkingSet64, $p.Threads.Count, "
               "[Environment]::ProcessorCount) -join ','")
    try:
        out = subprocess.run(["powershell", "-NoProfile", "-NonInteractive", "-Command", command],
                             capture_output=True, text=True, timeout=30, check=False)
        if out.returncode:
            return None
        start, cpu, rss, threads, cores = map(int, out.stdout.strip().split(","))
        if min(start, threads, cores) <= 0 or min(cpu, rss) < 0:
            return None
        return (pid, start, cpu, rss, threads, cores, time.monotonic_ns())
    except (OSError, ValueError, subprocess.SubprocessError):
        return None


def process_metrics(previous, current):
    """CPU is a wall-interval average normalized to visible logical processors."""
    fields = dict.fromkeys(("daemon_working_set_mib", "daemon_threads",
                            "daemon_cpu_seconds", "daemon_cpu_percent", "sample_interval_s"))
    if current is None:
        return fields
    _, _, ticks, rss, threads, cores, now = current
    fields.update(daemon_working_set_mib=rss // (1 << 20), daemon_threads=threads,
                  daemon_cpu_seconds=ticks / 10_000_000)
    if previous and current[:2] == previous[:2] and previous[5] == cores:
        elapsed = now - previous[6]
        delta = ticks - previous[2]
        if elapsed > 0 and 0 <= delta * 100 <= elapsed * cores:
            fields.update(sample_interval_s=elapsed / 1e9,
                          daemon_cpu_percent=round(delta * 10000 / (elapsed * cores), 3))
    return fields
