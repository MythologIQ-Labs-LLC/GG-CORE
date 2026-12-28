"""Research-only adaptive speculation with explicit risk escrow.

OS packed-range reads; no native model, hardware, or timing qualification.
"""
from __future__ import annotations

import json
import tempfile
from dataclasses import asdict, dataclass
from pathlib import Path

from native_trace_replay import digest, require
from packed_route_lab import (
    CHUNK, IDLE_STEPS, LAYERS, RESERVE, RESIDENT, SIZE,
    canonical, check_inputs, create_fixture, row_digest_from_fixture, run_policy,
)
from packed_transfer import PackedExpertTransfers, parse_manifest
from transfer_io import MAX_EXTENTS, MAX_LAB_BYTES, valid_key

# Two whole extents for the lab fixture. No training/tuning to challenge routes.
WASTE_LIMIT = 2 * SIZE
POLICIES = ("demand-only", "previous-row", "adaptive")
MAX_LAYERS = 512


@dataclass(frozen=True)
class Admission:
    keys: tuple
    risk_bytes: int
    estimated_steps: int


class AdaptiveAdmission:
    """Two completed same-layer observations + non-replenishing waste escrow.

    History is scoped to raw layer IDs. Current experts are unavailable to
    admit(); only settle() receives a completed demand row. Each selected
    extent must fit projected full payload/step bounds and unspent risk
    allowance. Settlement charges measured excess reads, including discarded
    partial transfers and complete but unconsumed transfers. Success does not
    earn new risk allowance.
    """

    def __init__(self, sizes, *, chunk, resident, reserve, idle_steps, waste_limit):
        require(type(sizes) is dict and 0 < len(sizes) <= MAX_EXTENTS and
                all(valid_key(k) and type(v) is int and 0 < v <= MAX_LAB_BYTES
                    for k, v in sizes.items()), "admission-inventory")
        require(all(type(v) is int for v in (chunk, resident, reserve, idle_steps, waste_limit))
                and 0 < chunk <= MAX_LAB_BYTES and 0 < resident <= MAX_LAB_BYTES
                and 0 <= reserve <= resident and 0 <= idle_steps <= 512
                and 0 <= waste_limit <= MAX_LAB_BYTES, "admission-limits")
        self.sizes = dict(sizes)
        self.chunk, self.cap = chunk, resident - reserve
        self.idle_steps, self.waste_limit = idle_steps, waste_limit
        self.waste_bytes = 0
        self.history = {}
        self.pending = None

    def admit(self, layer):
        require(self.pending is None, "unsettled-admission")
        require(type(layer) is int and 0 <= layer < MAX_LAYERS
                and any(k[0] == layer for k in self.sizes), "invalid-layer")
        previous = self.history.get(layer, ())
        candidates = ()
        if len(previous) == 2:
            # Retain previous ordering without seeing the current route.
            candidates = tuple(k for k in previous[-1] if k in previous[-2])
        chosen, risk, steps = [], 0, 0
        for key in candidates:
            size = self.sizes[key]
            cost = (size + self.chunk - 1) // self.chunk + 1  # digest/publish step
            if (risk + size <= self.cap
                    and risk + size <= self.waste_limit - self.waste_bytes
                    and steps + cost <= self.idle_steps):
                chosen.append(key)
                risk += size
                steps += cost
        plan = Admission(tuple(chosen), risk, steps)
        self.pending = (layer, plan)
        return plan

    def settle(self, layer, completed, excess_bytes):
        require(type(layer) is int and self.pending is not None
                and self.pending[0] == layer, "admission-layer-mismatch")
        _, plan = self.pending
        require(type(completed) is tuple and 1 <= len(completed) <= 64
                and all(valid_key(k) and k[0] == layer and k in self.sizes for k in completed)
                and len(completed) == len(set(completed)), "invalid-completed-row")
        require(type(excess_bytes) is int and 0 <= excess_bytes <= plan.risk_bytes
                and self.waste_bytes + excess_bytes <= self.waste_limit, "waste-escrow-exceeded")
        self.waste_bytes += excess_bytes
        self.history[layer] = (self.history.get(layer, ()) + (completed,))[-2:]
        self.pending = None


def run_adaptive(directory, manifest, manifest_sha, trace, trace_sha,
                 *, resident=RESIDENT, stage=CHUNK, chunk=CHUNK,
                 reserve=RESERVE, idle_steps=IDLE_STEPS, waste_limit=WASTE_LIMIT):
    rows = check_inputs(manifest, manifest_sha, trace, trace_sha, resident)
    _, ranges = parse_manifest(manifest, manifest_sha)
    policy = AdaptiveAdmission({k: r.extent.size for k, r in ranges.items()},
        chunk=chunk, resident=resident, reserve=reserve, idle_steps=idle_steps,
        waste_limit=waste_limit)
    receipts, ledger, hit_rows = [], [], []
    demand_bytes = demand_ready_steps = idle_work = 0
    with PackedExpertTransfers(directory, manifest, manifest_sha,
                               resident_bytes=resident, stage_bytes=stage,
                               chunk_bytes=chunk, demand_reserve=reserve) as lab:
        for row in rows:
            layer = row["layer"]
            before_bytes = lab.stats.bytes_read
            plan = policy.admit(layer)
            # Current experts are not passed into admission.
            predicted = [lab.submit(k, demand=False) for k in plan.keys]
            this_idle = 0
            for _ in range(idle_steps):
                if not lab.step():
                    break
                this_idle += 1
            require(all(t.status in ("queued", "active", "resident") for t in predicted),
                    "speculation-transfer-failed")
            # If short reads consumed the window, cancel the partial transfer;
            # do not dispatch it after the speculative budget has expired.
            for t in predicted:
                if t.status in ("queued", "active"):
                    require(lab.cancel(t), "speculation-cancel-failed")
            idle_work += this_idle
            prefetched_bytes = lab.stats.bytes_read - before_bytes
            require(0 <= prefetched_bytes <= plan.risk_bytes, "speculation-read-escrow")
            wanted = tuple((layer, e) for e in row["experts"])
            hits_before = lab.stats.demand_cache_hits
            demands = [lab.submit(k) for k in wanted]
            hits = lab.stats.demand_cache_hits - hits_before
            hit_rows.append(hits)
            for t in predicted:
                if t.key not in wanted and t.status == "resident":
                    require(lab.release(t.key), "speculation-release-failed")
            this_demand = 0
            while any(t.status in ("queued", "active") for t in demands):
                require(lab.step(), "demand-stalled")
                this_demand += 1
            require(all(t.status == "resident" for t in demands), "demand-not-ready")
            receipts.append(lab.consume_topk(wanted))
            expected_bytes = sum(lab.extents[k].size for k in wanted)
            measured = lab.stats.bytes_read - before_bytes
            excess = measured - expected_bytes
            # Count actual extra read traffic, not just scheduler discard
            # counters. Complete wrong guesses also charge the escrow.
            policy.settle(layer, wanted, excess)
            demand_bytes += expected_bytes
            demand_ready_steps += this_demand
            ledger.append(dict(layer=layer, admitted=[list(k) for k in plan.keys],
                risk_bytes=plan.risk_bytes, observed_prefetch_bytes=prefetched_bytes,
                charged_excess_bytes=excess, cumulative_waste_bytes=policy.waste_bytes,
                idle_work_steps=this_idle, demand_ready_steps=this_demand))
            for key in wanted:
                require(lab.release(key), "demand-release-failed")
            require(lab.reserved_bytes == lab.stage_bytes == lab.resident_bytes == 0,
                    "row-leaked-payload")
        stats = asdict(lab.stats)
        final = [lab.resident_bytes, lab.reserved_bytes, lab.stage_bytes]
        require(stats["bytes_read"] - demand_bytes == policy.waste_bytes,
                "waste-ledger-mismatch")
    return dict(policy="adaptive", route_rows=len(rows), route_payload_bytes=demand_bytes,
                route_consumer_sha256=digest(canonical(receipts)),
                demand_hits_per_row=hit_rows, idle_work_steps=idle_work,
                demand_ready_steps=demand_ready_steps, transfer=stats,
                waste_limit=waste_limit, waste_bytes=policy.waste_bytes,
                admission_ledger=ledger, final_resident_reserved_stage=final)


# Frozen challenge shapes: stable/change, alternation, and abrupt phase shifts.
# They are separate from the original mixed fixture and start with empty state.
CHALLENGES = {
    "stable-then-change": (((0, 1), (2, 3)), ((0, 1), (2, 3)),
                           ((0, 1), (2, 3)), ((0, 1), (2, 3)),
                           ((2, 3), (0, 1)), ((2, 3), (0, 1)),
                           ((2, 3), (0, 1)), ((2, 3), (0, 1))),
    "disjoint-alternation": (((0, 1), (2, 3)), ((2, 3), (0, 1))) * 4,
    "repeating-phase-shifts": (((0, 1), (2, 3)), ((0, 1), (2, 3)),
                               ((2, 3), (0, 1)), ((2, 3), (0, 1)),
                               ((0, 1), (2, 3)), ((0, 1), (2, 3)),
                               ((2, 3), (0, 1)), ((2, 3), (0, 1))),
}


def challenge_trace(template, patterns):
    doc = json.loads(template)
    doc["routes"] = [dict(position=i, layer=layer, experts=list(pair[j]))
                     for i, pair in enumerate(patterns) for j, layer in enumerate(LAYERS)]
    return canonical(doc)


def summarize(run):
    # Timing omitted from deterministic receipt; no speed claim.
    transfer = run["transfer"].copy()
    for name in list(transfer):
        if name.endswith("_ns"):
            transfer.pop(name)
    return dict(policy=run["policy"], consumer_sha256=run["route_consumer_sha256"],
        demanded_bytes=run["route_payload_bytes"], read_bytes=transfer["bytes_read"],
        read_calls=transfer["read_calls"], copied_bytes=transfer["bytes_copied"],
        excess_read_bytes=transfer["bytes_read"] - run["route_payload_bytes"],
        ready_hits=sum(run["demand_hits_per_row"]), idle_work_steps=run["idle_work_steps"],
        demand_ready_steps=run["demand_ready_steps"],
        total_work_steps=run["idle_work_steps"] + run["demand_ready_steps"],
        peak_resident_reserved_bytes=transfer["peak_resident_reserved_bytes"],
        peak_stage_bytes=transfer["peak_stage_bytes"],
        final_resident_reserved_stage=run["final_resident_reserved_stage"])


def execute(directory):
    manifest, original = create_fixture(directory)
    manifest_sha = digest(manifest)
    traces = {"original-mixed": original, **{
        name: challenge_trace(original, shapes) for name, shapes in CHALLENGES.items()}}
    cases = {}
    for name, trace in traces.items():
        trace_sha = digest(trace)
        rows = check_inputs(manifest, manifest_sha, trace, trace_sha, RESIDENT)
        expected = digest(canonical([row_digest_from_fixture(r) for r in rows]))
        trials = []
        for order in (POLICIES, POLICIES[::-1]):
            runs = []
            for mode in order:
                if mode == "adaptive":
                    run = run_adaptive(directory, manifest, manifest_sha, trace, trace_sha)
                else:
                    run = run_policy(directory, manifest, manifest_sha, trace, trace_sha,
                                     speculate=(mode == "previous-row"))
                    run["policy"] = mode
                summary = summarize(run)
                require(summary["consumer_sha256"] == expected, "route-content-parity")
                require(summary["final_resident_reserved_stage"] == [0, 0, 0], "row-leaked-payload")
                if mode == "adaptive":
                    summary["admission_ledger"] = run["admission_ledger"]
                    require(0 <= summary["excess_read_bytes"] <= WASTE_LIMIT, "waste-bound")
                runs.append(summary)
            trials.append(dict(order=list(order), runs=runs))
        require({r["policy"]: r for r in trials[0]["runs"]} ==
                {r["policy"]: r for r in trials[1]["runs"]}, "non-time-replay-mismatch")
        # Both independent replays produced identical per-row ledger. Retain
        # it once while preserving both run summaries.
        ledger = next(r["admission_ledger"] for r in trials[0]["runs"]
                      if r["policy"] == "adaptive")
        for trial in trials:
            for run in trial["runs"]:
                run.pop("admission_ledger", None)
        cases[name] = dict(trace_sha256=trace_sha, expected_consumer_sha256=expected,
                           route_rows=len(rows), trials=trials, adaptive_admission_ledger=ledger)
    return dict(classification="SYNTHETIC_ADAPTIVE_HOST_IO_ONLY", manifest_sha256=manifest_sha,
                policy_parameters=dict(confirmation_rows=2, waste_budget_bytes=WASTE_LIMIT,
                    idle_steps_per_row=IDLE_STEPS, resident_cap=RESIDENT, demand_reserve=RESERVE,
                    chunk_bytes=CHUNK), cases=cases, physical_disk_io="NOT_MEASURED",
                os_page_cache="UNCONTROLLED", overlapping_compute="NOT_RUN",
                model_gpu_device_proof="NOT_RUN", native_performance="NOT_QUALIFIED")


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        print(json.dumps(execute(Path(d)), indent=2, sort_keys=True))
