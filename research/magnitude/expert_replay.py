#!/usr/bin/env python3
"""Isolated #289 experiment: synthetic routes and logical transfer accounting.

No GG-CORE dependency, model, network, or device API. No runtime timing claim.
Each policy receives identical routes and immutable expert sizes. Prefetch
assumes the transfer completes before demand; this is an optimistic accounting
bound, not measured overlap. All caches and staging have separate byte limits.
"""
from __future__ import annotations

import argparse
import collections
import hashlib
import json
import random
import tempfile
import unittest
from dataclasses import dataclass, asdict
from pathlib import Path

MiB = 1 << 20
Key = tuple[int, int]


@dataclass(frozen=True)
class Step:
    token: int
    layer: int
    experts: tuple[Key, ...]


class Cache:
    """Byte-bounded LRU or periodically aged frequency cache."""
    def __init__(self, capacity: int, policy: str):
        if capacity < 0 or policy not in ("lru", "lfu"):
            raise ValueError("invalid cache")
        self.capacity, self.policy = capacity, policy
        self.entries: collections.OrderedDict[Key, int] = collections.OrderedDict()
        self.freq: dict[Key, int] = {}
        self.used = self.peak = 0

    def __contains__(self, key: Key) -> bool:
        return key in self.entries

    def hit(self, key: Key) -> None:
        self.freq[key] = self.freq.get(key, 0) + 1
        self.entries.move_to_end(key)

    def insert(self, key: Key, size: int) -> None:
        if size <= 0:
            raise ValueError("invalid extent")
        if key in self:
            if self.entries[key] != size:
                raise ValueError("changed expert identity")
            self.hit(key)
            return
        if size > self.capacity:
            return
        while self.used + size > self.capacity:
            victim = next(iter(self.entries)) if self.policy == "lru" else min(
                self.entries, key=lambda e: self.freq[e])
            self.used -= self.entries.pop(victim)
            del self.freq[victim]
        self.entries[key] = size
        self.freq[key] = 1
        self.used += size
        self.peak = max(self.peak, self.used)

    def age(self) -> None:
        if self.policy == "lfu":
            self.freq = {k: max(1, v // 2) for k, v in self.freq.items()}


@dataclass
class Stats:
    choices: int = 0
    gpu_hits: int = 0
    host_hits: int = 0
    ssd_bytes: int = 0
    h2d_bytes: int = 0
    demand_ssd_bytes: int = 0
    demand_h2d_bytes: int = 0
    spec_ssd_bytes: int = 0
    spec_h2d_bytes: int = 0
    spec_useful_bytes: int = 0
    spec_wasted_bytes: int = 0
    spec_ssd_useful_bytes: int = 0
    spec_ssd_wasted_bytes: int = 0
    spec_count: int = 0
    spec_hits: int = 0


class Replay:
    def __init__(self, sizes: dict[Key, int], gpu_budget: int, host_budget: int,
                 staging_budget: int, strategy: str, warm: list[Step]):
        if strategy not in ("static", "lru", "lfu", "lru_ram_prefetch", "lru_ssd_prefetch", "lru_ram_guarded", "lru_ssd_guarded"):
            raise ValueError("unknown strategy")
        self.sizes, self.strategy = sizes, strategy
        self.spec = strategy.endswith(("prefetch", "guarded"))
        self.guarded = strategy.endswith("guarded")
        self.allow_disk = "_ssd_" in strategy
        self.stage_budget = staging_budget if self.spec else 0
        if not 0 <= self.stage_budget <= min(gpu_budget, host_budget):
            raise ValueError("staging exceeds budget")
        self.gpu_budget, self.host_budget = gpu_budget, host_budget
        self.gpu = Cache(gpu_budget - self.stage_budget, "lfu" if strategy == "lfu" else "lru")
        self.host = Cache(host_budget - self.stage_budget, "lfu" if strategy == "lfu" else "lru")
        self.previous: dict[int, tuple[Key, ...]] = {}
        self.history: dict[int, collections.deque[tuple[int,int]]] = collections.defaultdict(lambda: collections.deque(maxlen=8))
        self.stats = Stats()
        self.stage_peak = 0
        self.total_gpu_peak = self.total_host_peak = 0
        self.last_plan: tuple[Key, ...] = ()
        self.trace_hash = hashlib.sha256()
        if strategy == "static":
            # Calibration-only top frequency per byte, never seeing trial routes.
            counts = collections.Counter(k for s in warm for k in s.experts)
            for k in sorted(counts, key=lambda e: (-counts[e]/sizes[e], e)):
                if sizes[k] <= self.gpu.capacity - self.gpu.used:
                    self.gpu.insert(k, sizes[k])

    def observe_peak(self, staged: int) -> None:
        # Conservative: same staged bytes charged in BOTH domains.
        assert self.gpu.used + staged <= self.gpu_budget
        assert self.host.used + staged <= self.host_budget
        self.stage_peak = max(self.stage_peak, staged)
        self.total_gpu_peak = max(self.total_gpu_peak, self.gpu.used + staged)
        self.total_host_peak = max(self.total_host_peak, self.host.used + staged)

    def prefetch(self, layer: int) -> dict[Key, bool]:
        """Past routes only; staging does not evict demand cache entries."""
        plan: dict[Key, bool] = {}
        remaining = self.stage_budget
        history = self.history[layer]
        # Guard uses only past same-layer route overlap (byte weighted).
        # A reserved staging budget remains charged even when the gate refuses.
        if self.guarded and (len(history) < 8 or
                4 * sum(x[0] for x in history) < 3 * sum(x[1] for x in history)):
            self.last_plan = ()
            return plan
        for k in self.previous.get(layer, ()):
            size = self.sizes[k]
            if k in self.gpu or size > remaining:
                continue
            disk = k not in self.host
            if disk and not self.allow_disk:
                continue
            plan[k] = disk
            remaining -= size
            self.stats.h2d_bytes += size
            self.stats.spec_h2d_bytes += size
            self.stats.spec_count += 1
            if disk:
                self.stats.ssd_bytes += size
                self.stats.spec_ssd_bytes += size
        self.last_plan = tuple(plan)
        return plan

    def step(self, step: Step) -> None:
        if len(set(step.experts)) != len(step.experts) or any(
                k[0] != step.layer or k not in self.sizes for k in step.experts):
            raise ValueError("invalid route")
        # The prediction routine is passed only layer, not demand expert IDs.
        staged = self.prefetch(step.layer) if self.spec else {}
        staged_bytes = sum(self.sizes[k] for k in staged)
        self.observe_peak(staged_bytes)
        self.trace_hash.update(json.dumps(asdict(step), separators=(",", ":")).encode() + b"\n")
        for k in step.experts:
            size = self.sizes[k]
            self.stats.choices += 1
            if k in self.gpu:
                self.stats.gpu_hits += 1
                self.gpu.hit(k)
            else:
                if k in staged:
                    disk = staged.pop(k)
                    staged_bytes -= size
                    self.stats.spec_hits += 1
                    self.stats.spec_useful_bytes += size
                    if disk:
                        self.stats.spec_ssd_useful_bytes += size
                        self.host.insert(k, size)
                    elif k in self.host:
                        self.host.hit(k)
                else:
                    self.stats.h2d_bytes += size
                    self.stats.demand_h2d_bytes += size
                    if k in self.host:
                        self.stats.host_hits += 1
                        self.host.hit(k)
                    else:
                        self.stats.ssd_bytes += size
                        self.stats.demand_ssd_bytes += size
                        self.host.insert(k, size)
                if self.strategy != "static":
                    self.gpu.insert(k, size)
            self.observe_peak(staged_bytes)
        for k, disk in staged.items():
            self.stats.spec_wasted_bytes += self.sizes[k]
            if disk:
                self.stats.spec_ssd_wasted_bytes += self.sizes[k]
        prior = self.previous.get(step.layer, ())
        if prior:
            actual = set(step.experts)
            self.history[step.layer].append((sum(self.sizes[k] for k in prior if k in actual),
                                             sum(self.sizes[k] for k in prior)))
        self.previous[step.layer] = step.experts
        if step.layer == 0 and step.token % 16 == 0:
            self.gpu.age()
            self.host.age()

    def reset_measurement(self) -> None:
        self.stats = Stats()
        self.trace_hash = hashlib.sha256()
        self.stage_peak = 0
        self.total_gpu_peak = self.gpu.used
        self.total_host_peak = self.host.used

    def result(self) -> dict:
        st = self.stats
        assert st.ssd_bytes == st.demand_ssd_bytes + st.spec_ssd_bytes
        assert st.h2d_bytes == st.demand_h2d_bytes + st.spec_h2d_bytes
        assert st.spec_h2d_bytes == st.spec_useful_bytes + st.spec_wasted_bytes
        assert st.spec_ssd_bytes == st.spec_ssd_useful_bytes + st.spec_ssd_wasted_bytes
        assert st.spec_hits <= st.spec_count
        return {**asdict(st), "route_sha256": self.trace_hash.hexdigest(),
                "gpu_peak_bytes": self.total_gpu_peak, "host_peak_bytes": self.total_host_peak,
                "stage_peak_each_domain_bytes": self.stage_peak}


def build_trace(kind: str, seed: int, layers: int = 16, experts: int = 32,
                tokens: int = 256) -> list[Step]:
    rng = random.Random(seed)
    trace = []
    previous: dict[int, list[int]] = {}
    for t in range(tokens):
        for layer in range(layers):
            shift = (t // 32 * 8) if kind == "shift" else 0
            hot = [(layer * 3 + shift + i) % experts for i in range(8)]
            if kind == "uniform":
                chosen = rng.sample(range(experts), 4)
            elif kind == "cycle":
                chosen = [(t * 4 + layer + j) % experts for j in range(4)]
            elif kind in ("local", "shift"):
                last = previous.get(layer, [])
                # Bursty routes: carry over individual experts, then select hot
                # experts, with a small cold tail.
                chosen = [k for k in last if k in hot and rng.random() < 0.75]
                while len(chosen) < 4:
                    k = rng.choice(hot if rng.random() < 0.9 else list(range(experts)))
                    if k not in chosen:
                        chosen.append(k)
            else:
                raise ValueError(kind)
            previous[layer] = chosen
            trace.append(Step(t, layer, tuple((layer, k) for k in chosen)))
    return trace


def run(sizes: dict[Key, int], trace: list[Step], strategy: str,
        gpu: int, host: int, stage: int, calibration_tokens: int = 16) -> dict:
    warm = [s for s in trace if s.token < calibration_tokens]
    trial = [s for s in trace if s.token >= calibration_tokens]
    replay = Replay(sizes, gpu, host, stage, strategy, warm)
    for step in warm:
        replay.step(step)
    replay.reset_measurement()
    for step in trial:
        replay.step(step)
    return replay.result()


def experiment() -> dict:
    sizes = {(l, e): (1 + ((l * 17 + e * 13) % 4)) * MiB
             for l in range(16) for e in range(32)}
    policies = ("static", "lru", "lfu", "lru_ram_prefetch", "lru_ssd_prefetch", "lru_ram_guarded", "lru_ssd_guarded")
    rows = []
    for gpu, host in ((96, 96), (96, 288), (192, 576)):
        for kind in ("local", "shift", "uniform", "cycle"):
            for seed in (11, 23, 47):
                trace = build_trace(kind, seed)
                group = []
                for policy in policies:
                    result = run(sizes, trace, policy, gpu * MiB, host * MiB, 8 * MiB)
                    group.append({"workload": kind, "seed": seed, "gpu_budget_mib": gpu,
                                  "host_budget_mib": host, "policy": policy, **result})
                assert len({r["route_sha256"] for r in group}) == 1
                assert len({r["choices"] for r in group}) == 1
                rows.extend(group)
    return {"classification": "SYNTHETIC_ROUTE_ACCOUNTING_ONLY",
            "parameters": {"layers": 16, "experts_per_layer": 32, "top_k": 4, "tokens": 256,
                           "calibration_tokens": 16, "expert_size_mib": [1,2,3,4],
                           "staging_budget_mib_each_domain": 8,
                           "prefetch": "prior token same layer; optimistic completed transfer before demand",
                           "guard": "prior eight same-layer overlaps >=75% byte weighted; otherwise no issue",
                           "cache": "host/GPU inclusive allowed; each charged separately; no compute/KV included"},
            "rows": rows}


class Checks(unittest.TestCase):
    def test_exact_budget_and_variable_sizes(self):
        c = Cache(5, "lru")
        c.insert((0,0), 3)
        c.insert((0,1), 2)
        c.hit((0,0))
        c.insert((0,2), 4)
        self.assertEqual((c.used, list(c.entries)), (4, [(0,2)]))
        c.insert((0,3), 6)
        self.assertNotIn((0,3), c)
        self.assertLessEqual(c.peak, 5)

    def test_lfu_retains_hot_expert(self):
        c = Cache(2, "lfu")
        c.insert((0,0), 1)
        c.hit((0,0))
        c.insert((0,1), 1)
        c.insert((0,2), 1)
        self.assertIn((0,0), c)
        self.assertNotIn((0,1), c)

    def test_invalid_route(self):
        r = Replay({(0,0):1}, 2, 2, 1, "lru", [])
        for s in (Step(0,0,((0,0),(0,0))), Step(0,1,((0,0),)), Step(0,0,((0,7),))):
            with self.assertRaises(ValueError):
                r.step(s)

    def test_zero_staging_matches_lru(self):
        sizes = {(0,k):1 for k in range(4)}
        trace = [Step(t,0,((0,t%4),)) for t in range(10)]
        a = run(sizes,trace,"lru",1,2,0,0)
        b = run(sizes,trace,"lru_ssd_prefetch",1,2,0,0)
        self.assertEqual(a,b)

    def test_no_future_route_access(self):
        sizes = {(l,k):1 for l in range(2) for k in range(4)}
        a = Replay(sizes, 2, 3, 1, "lru_ssd_prefetch", [])
        b = Replay(sizes, 2, 3, 1, "lru_ssd_prefetch", [])
        for r in (a,b):
            r.step(Step(0,0,((0,1),)))
            r.step(Step(0,1,((1,0),)))
            r.step(Step(1,1,((1,1),)))
        a.step(Step(1,0,((0,1),)))
        b.step(Step(1,0,((0,3),)))
        self.assertEqual(a.last_plan,b.last_plan)
        self.assertEqual(a.last_plan,((0,1),))
        self.assertEqual(a.stats.spec_hits,1)
        self.assertEqual(b.stats.spec_hits,0)
        self.assertGreater(b.stats.spec_wasted_bytes,0)

    def test_speculative_stage_charged_in_both_domains(self):
        sizes = {(0,k):2 for k in range(4)}
        trace = [Step(t,0,((0,t%4),)) for t in range(30)]
        r = run(sizes,trace,"lru_ssd_prefetch",4,6,2,0)
        self.assertLessEqual(r["gpu_peak_bytes"],4)
        self.assertLessEqual(r["host_peak_bytes"],6)
        self.assertLessEqual(r["stage_peak_each_domain_bytes"],2)

    def test_same_routes_all_policies(self):
        trace = build_trace("shift", 11, tokens=22)
        sizes = {(l,k):1 for l in range(16) for k in range(32)}
        a = [run(sizes,trace,p,48,128,4) for p in
             ("static","lru","lfu","lru_ram_prefetch","lru_ssd_prefetch","lru_ram_guarded","lru_ssd_guarded")]
        self.assertEqual(len({r["route_sha256"] for r in a}),1)
        self.assertEqual(len({r["choices"] for r in a}),1)

    def test_guard_blocks_cyclic_no_locality(self):
        sizes = {(0,k):1 for k in range(4)}
        trace = [Step(t,0,((0,t%4),)) for t in range(24)]
        result = run(sizes,trace,"lru_ssd_guarded",2,2,1,0)
        self.assertEqual(result["spec_count"],0)

    def test_guard_allows_repeated_working_set(self):
        sizes = {(l,k):1 for l in range(2) for k in range(4)}
        trace = [Step(t,l,((l,1),)) for t in range(24) for l in range(2)]
        result = run(sizes,trace,"lru_ssd_guarded",2,2,1,0)
        self.assertGreater(result["spec_hits"],0)
        self.assertEqual(result["spec_count"],result["spec_hits"])

    def test_reproducible_trace(self):
        self.assertEqual(build_trace("local",11,tokens=6), build_trace("local",11,tokens=6))
        self.assertNotEqual(build_trace("local",11,tokens=6), build_trace("local",23,tokens=6))

    def test_read_only_extent_fixture_integrity(self):
        # Physical fixture I/O only; no timing or target SSD claim. Verify
        # exact offset/length/hash, reject truncation and modified contents.
        records = [b"A"*4096, b"B"*2048]
        manifest = [(0,4096,hashlib.sha256(records[0]).hexdigest()),
                    (4096,2048,hashlib.sha256(records[1]).hexdigest())]
        def read_extent(path, entry):
            off, n, digest = entry
            with path.open("rb") as f:
                f.seek(off)
                payload = f.read(n)
            if len(payload) != n or hashlib.sha256(payload).hexdigest() != digest:
                raise ValueError("extent integrity")
            return payload
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "weights.bin"
            p.write_bytes(b"".join(records))
            self.assertEqual(read_extent(p,manifest[1]),records[1])
            p.write_bytes(records[0]+b"C"*2048)
            with self.assertRaises(ValueError):
                read_extent(p,manifest[1])
            p.write_bytes(records[0])
            with self.assertRaises(ValueError):
                read_extent(p,manifest[1])


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument("--out", type=Path)
    args = parser.parse_args()
    if args.self_test:
        suite = unittest.defaultTestLoader.loadTestsFromTestCase(Checks)
        if not unittest.TextTestRunner(verbosity=2).run(suite).wasSuccessful():
            raise SystemExit(1)
        return
    result = json.dumps(experiment(), indent=2, sort_keys=True) + "\n"
    if args.out:
        args.out.write_text(result)
    else:
        print(result,end="")


if __name__ == "__main__":
    main()
