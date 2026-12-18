"""Device-wide NVIDIA memory evidence for the single-GPU development journey.

Use a dedicated idle GPU. Other applications affect device totals. A return
to baseline cannot establish attribution to individual CUDA allocations.
"""
import hashlib
import re
import subprocess
import time


def reading():
    try:
        out = subprocess.run(["nvidia-smi", "--query-gpu=uuid,memory.used,memory.total",
                              "--format=csv,noheader,nounits"], capture_output=True,
                             text=True, timeout=5, check=True)
        rows = out.stdout.strip().splitlines()
        if len(rows) != 1:
            return None
        uuid, used, total = (part.strip() for part in rows[0].split(","))
        if not re.fullmatch(r"GPU-[0-9a-fA-F-]+", uuid) or not (used.isdecimal() and total.isdecimal()):
            return None
        if not 0 <= int(used) <= int(total) or not int(total):
            return None
        return hashlib.sha256(uuid.encode()).hexdigest(), int(used), int(total)
    except (OSError, ValueError, subprocess.SubprocessError):
        return None


class DeviceMemory:
    def __init__(self, receipt):
        self.identity = None
        self.report = receipt["gpu_reclamation"] = {"scope": "single-device-wide-MiB", "samples": {}}

    def sample(self, label):
        point = reading()
        value = None
        if point is not None:
            key, used, total = point
            if self.identity is None:
                self.identity = (key, total)
            if self.identity == (key, total):
                value = used
        self.report["samples"].setdefault(label, []).append(value)
        return value

    def window(self, label):
        values = [self.sample(label)]
        for _ in range(2):
            time.sleep(0.5)
            values.append(self.sample(label))
        return values[0]

    def verdict(self, shutdowns, slack):
        self.report["slack_mib"] = slack
        failures = []
        samples = self.report["samples"]
        baseline = samples.get("before_serve", [])
        if len(baseline) != 3 or None in baseline or max(baseline) - min(baseline) > slack:
            failures.append("unstable-or-missing-baseline")
        else:
            floor = min(baseline)
            for label in ("after_generate", "after_restart"):
                points = samples.get(label, [])
                if not points or None in points or min(points) <= max(baseline) + slack:
                    failures.append(label + "-gpu-residency-unconfirmed")
            for label in ("unload", "between_daemons", "after_stop"):
                points = samples.get(label, [])
                if len(points) != 3 or None in points:
                    failures.append(label + "-missing-sample")
                elif max(points) > floor + slack:
                    failures.append(label + "-above-baseline")
                elif min(points) < floor - slack:
                    failures.append(label + "-baseline-drift")
        if len(shutdowns) != 2 or any(s["forced_kill"] or s["exit"] != 0 for s in shutdowns):
            failures.append("unclean-or-missing-shutdown")
        self.report["failures"] = failures
        self.report["verdict"] = "FAIL" if failures else "PASS"
        return not failures
