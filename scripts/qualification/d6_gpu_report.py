"""GPU section of the native adaptive DEV-RUN report (#50, #137). Read-only.

States what the receipt recorded and nothing more: the layer count used, the daemon's own
CUDA detection (`unknown` unless the hardware profile verified it either way) and the
per-process VRAM series around each switch. The daemon reports no GPU-pressure cause, so a
switch is never attributed to GPU pressure: without bracketing VRAM samples the entry reads
`no_vram_samples`, and with them `not_established`."""
import statistics
from collections import Counter

VERIFIED = ("verified_available", "verified_unavailable")
BEFORE_MS, FIRST_AFTER_MS, MIN_AFTER = 5000, 2000, 3


def require(condition):
    if not condition:
        raise ValueError("invalid GPU evidence")


def layers(result):
    if "n_gpu_layers" not in result:
        return "not_recorded"  # Receipts older than the parameter; the harness pinned 0 then.
    value = result["n_gpu_layers"]
    require(type(value) is int and value >= 0)
    return value


def detection(identity):
    """The daemon's CUDA availability; anything but a verified value is unknown."""
    hardware = identity.get("hardware") if isinstance(identity, dict) else None
    cuda = hardware.get("cuda") if isinstance(hardware, dict) else None
    return cuda if isinstance(cuda, str) and cuda in VERIFIED else "unknown"


def vram_rows(vram):
    """(status, every sample, the samples that carry a number)."""
    if vram is None:
        return "not_recorded", [], []
    require(isinstance(vram, dict) and vram.get("status") in ("sampled", "not_sampled")
            and isinstance(vram.get("samples"), list))
    for row in vram["samples"]:
        require(isinstance(row, dict) and type(row.get("t_ms")) is int
                and type(row.get("available")) is bool)
        used = row.get("used_mib")
        require(type(used) is int and used >= 0 if row["available"] else used is None)
    return vram["status"], vram["samples"], [r for r in vram["samples"] if r["available"]]


def around(rows, at, window):
    before = [r["used_mib"] for r in rows if at - BEFORE_MS <= r["t_ms"] <= at - 300]
    late = [r for r in rows if at <= r["t_ms"] <= at + window]
    after = [r["used_mib"] for r in late]
    # A gap across the switch itself is not coverage, however many samples follow it.
    if not before or len(after) < MIN_AFTER or late[0]["t_ms"] - at > FIRST_AFTER_MS:
        return {"vram": "unavailable", "gpu_pressure": "no_vram_samples"}
    return {"vram": "sampled", "before_mib": statistics.median(before), "peak_after_mib": max(after),
            "final_mib": after[-1], "samples_after": len(after), "gpu_pressure": "not_established"}


def per_switch(rows, seen, cutoff):
    """VRAM around each switch, from samples taken before the unload request."""
    if type(cutoff) is int:
        rows = [r for r in rows if r["t_ms"] < cutoff]
    result = []
    for i, switch in enumerate(seen):
        at, window = switch["at_unix_ms"], 30000
        if i + 1 < len(seen):
            window = min(window, seen[i + 1]["at_unix_ms"] - at - 1)
        result.append(dict(at_unix_ms=at, to_tier=switch.get("to_tier"), **around(rows, at, window)))
    return result


def after_unload(rows, empty):
    done = empty.get("completed_ms")
    late = [r["used_mib"] for r in rows if type(done) is int and r["t_ms"] >= done]
    return late[-1] if late else None


def gpu_section(result, seen):
    run = result["run"]
    identity, empty = run.get("identity"), run.get("no_resident")
    empty = empty if isinstance(empty, dict) else {}
    status, every, usable = vram_rows(run.get("vram"))
    cuda = detection(identity)
    target = identity.get("target") if isinstance(identity, dict) else None
    reasons = Counter(str(r.get("reason")) for r in every if not r["available"])
    return {"n_gpu_layers": layers(result), "cuda_detection": cuda,
            "gpu_detected": cuda == "verified_available",
            "selection_target": target if isinstance(target, str) else "unknown",
            "vram": {"status": status, "samples": len(every), "available": len(usable),
                     "unavailable": dict(reasons)},
            "switches": per_switch(usable, seen, empty.get("requested_ms")),
            "after_unload_mib": after_unload(usable, empty)}


def vram_observed(section):
    """For a GPU run: every switch and the unload carry per-process VRAM numbers."""
    switches = section["switches"]
    return (bool(switches) and all(s["vram"] == "sampled" for s in switches)
            and section["after_unload_mib"] is not None)
