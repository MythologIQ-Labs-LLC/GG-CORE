"""Windows process memory counters and a peak sampler for measurement gates."""
import ctypes
import threading
from ctypes import wintypes

from campaign_a_consolidated import require
from journey_cli import JourneyError


class Counters(ctypes.Structure):
    _fields_ = [("cb", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
        (name, ctypes.c_size_t) for name in (
            "peak_working_set", "working_set", "peak_paged", "paged", "peak_nonpaged",
            "nonpaged", "pagefile", "peak_commit", "private")]


def counters(handle):
    """OS counters of the daemon process, read through its own process handle."""
    data = Counters()
    data.cb = ctypes.sizeof(data)
    read = ctypes.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    read.argtypes = [wintypes.HANDLE, ctypes.c_void_p, wintypes.DWORD]
    require(read(handle, ctypes.byref(data), data.cb), "memory-sample")
    return {k: getattr(data, k) for k in ("private", "working_set", "peak_commit")}


class Sampler:
    """Highest private bytes and working set seen while the block runs."""
    def __init__(self, read, interval=0.005):
        self.read, self.interval, self.done = read, interval, threading.Event()
        self.peak, self.count, self.error = {"private": 0, "working_set": 0}, 0, None

    def _loop(self):
        try:
            while not self.done.is_set():
                now = self.read()
                self.peak = {k: max(v, now[k]) for k, v in self.peak.items()}
                self.count += 1
                self.done.wait(self.interval)
        except (JourneyError, OSError) as exc:
            self.error = exc

    def __enter__(self):
        self.thread = threading.Thread(target=self._loop, daemon=True)
        self.thread.start()
        return self

    def __exit__(self, *exc):
        self.done.set()
        self.thread.join(10)
        require(self.error is None and self.count > 0, "memory-sampler")
