"""Bounded demand-only expert retention: synthetic packed-file research, not GG-CORE runtime."""
from __future__ import annotations

import json
import tempfile
from collections import OrderedDict
from pathlib import Path

from adaptive_spec_lab import CHALLENGES, challenge_trace
from native_trace_replay import digest, require
from packed_route_lab import (
    CHUNK, SIZE, canonical, check_inputs, create_fixture, row_digest_from_fixture,
)
from packed_transfer import PackedExpertTransfers

CAPS = (2 * SIZE, 4 * SIZE, 6 * SIZE, 8 * SIZE)
MODES = ("row-release", "demand-lru")


def run_retention(directory, manifest, manifest_sha, trace, trace_sha, *,
                  resident, mode, stage=CHUNK, chunk=CHUNK):
    """Consume complete rows; retain only previously demanded verified payloads.

    One inventory, descriptor and synthetic request lifetime. No cross-request
    cache, speculation, async transfer or retry. Only a completed row can
    become evictable. Pins are row-local; the whole top-k must fit at once.
    """
    require(mode in MODES, "retention-mode")
    rows = check_inputs(manifest, manifest_sha, trace, trace_sha, resident)
    lru = OrderedDict()
    ledger, row_digests = [], []
    totals = dict(demand_bytes=0, hit_bytes=0, missed_bytes=0,
                  hit_count=0, evictions=0, evicted_bytes=0, transfer_steps=0)
    with PackedExpertTransfers(directory, manifest, manifest_sha,
                               resident_bytes=resident, stage_bytes=stage,
                               chunk_bytes=chunk) as lab:
        for row in rows:
            wanted = tuple((row["layer"], e) for e in row["experts"])
            # Preflight the complete row before modifying residency. Never
            # evict a currently wanted key, even if it is the oldest.
            lab.source.assert_current()
            require(lab.resident_bytes == sum(lru.values()) == lab.reserved_bytes
                    and lab.stage_bytes == 0, "retention-ledger-mismatch")
            hit = tuple(k for k in wanted if k in lru)
            missing = tuple(k for k in wanted if k not in lru)
            hit_bytes = sum(lab.extents[k].size for k in hit)
            missing_bytes = sum(lab.extents[k].size for k in missing)
            require(hit_bytes + missing_bytes <= resident, "whole-topk-over-resident-budget")
            victims = []
            for k in tuple(lru):
                if lab.resident_bytes + missing_bytes <= resident:
                    break
                if k in wanted:
                    continue
                size = lru.pop(k)
                require(lab.release(k), "retention-eviction-failed")
                victims.append((k, size))
            require(lab.resident_bytes + missing_bytes <= resident, "retention-admission-failed")
            before_read = lab.stats.bytes_read
            before_hits = lab.stats.demand_cache_hits
            tickets = [lab.submit(k) for k in wanted]
            steps = 0
            while any(t.status in ("queued", "active") for t in tickets):
                require(lab.step(), "retention-stalled")
                steps += 1
                # Stop at the first refusal/failure; the context manager
                # cancels any remaining queued/active demands without retry.
                require(all(t.status in ("queued", "active", "resident") for t in tickets),
                        "retention-demand-failed")
            require(all(t.status == "resident" for t in tickets), "retention-demand-failed")
            require(lab.stats.bytes_read - before_read == missing_bytes
                    and lab.stats.demand_cache_hits - before_hits == len(hit),
                    "retention-read-ledger")
            row_digests.append(lab.consume_topk(wanted))
            # Recency is updated only after completed, verified consumption.
            for k in wanted:
                lru[k] = lab.extents[k].size
                lru.move_to_end(k)
            totals["demand_bytes"] += hit_bytes + missing_bytes
            totals["hit_bytes"] += hit_bytes
            totals["missed_bytes"] += missing_bytes
            totals["hit_count"] += len(hit)
            totals["evictions"] += len(victims)
            totals["evicted_bytes"] += sum(size for _, size in victims)
            totals["transfer_steps"] += steps
            ledger.append(dict(position=row["position"], layer=row["layer"],
                               hits=[list(k) for k in hit],
                               misses=[list(k) for k in missing],
                               evictions=[list(k) for k, _ in victims],
                               read_bytes=missing_bytes, steps=steps,
                               resident_bytes=lab.resident_bytes))
            require(lab.resident_bytes == sum(lru.values()) <= resident
                    and lab.reserved_bytes == lab.resident_bytes
                    and lab.stage_bytes == 0, "retention-residency-mismatch")
            if mode == "row-release":
                for k in tuple(lru):
                    require(lab.release(k), "retention-release-failed")
                    del lru[k]
        # The bounded cache is private to this invocation; teardown is explicit.
        for k in tuple(lru):
            require(lab.release(k), "retention-release-failed")
            del lru[k]
        final = [lab.resident_bytes, lab.reserved_bytes, lab.stage_bytes]
        require(final == [0, 0, 0], "retention-leaked-payload")
        require(totals["missed_bytes"] == lab.stats.bytes_read == lab.stats.bytes_copied
                and totals["demand_bytes"] == totals["hit_bytes"] + totals["missed_bytes"]
                and totals["hit_count"] == lab.stats.demand_cache_hits
                and lab.stats.bytes_discarded == 0, "retention-total-ledger")
        stats = lab.stats
        return dict(mode=mode, capacity_bytes=resident, **totals,
                    os_read_calls=stats.read_calls, os_read_bytes=stats.bytes_read,
                    peak_reserved_bytes=stats.peak_resident_reserved_bytes,
                    peak_stage_bytes=stats.peak_stage_bytes,
                    consumer_sha256=digest(canonical(row_digests)),
                    final_resident_reserved_stage=final, rows=ledger)


def execute(directory):
    manifest, original = create_fixture(directory)
    manifest_sha = digest(manifest)
    traces = {"original-mixed": original, **{
        name: challenge_trace(original, shape) for name, shape in CHALLENGES.items()}}
    cases = []
    for name, trace in traces.items():
        trace_sha = digest(trace)
        expected = digest(canonical([row_digest_from_fixture(r)
                           for r in check_inputs(manifest, manifest_sha, trace, trace_sha, CAPS[0])]))
        for cap in CAPS:
            trials = []
            for order in (MODES, MODES[::-1]):
                runs = [run_retention(directory, manifest, manifest_sha, trace, trace_sha,
                                      resident=cap, mode=mode) for mode in order]
                require(all(r["consumer_sha256"] == expected for r in runs), "retention-oracle")
                trials.append(dict(order=list(order), runs=runs))
            by_mode = [{r["mode"]: r for r in trial["runs"]} for trial in trials]
            require(by_mode[0] == by_mode[1], "retention-order-drift")
            baseline, retained = (by_mode[0][mode] for mode in MODES)
            require(retained["os_read_bytes"] <= baseline["os_read_bytes"], "unexpected-extra-read")
            cases.append(dict(trace=name, trace_sha256=trace_sha, capacity_bytes=cap,
                              expected_consumer_sha256=expected, trials=trials))
    return dict(classification="SYNTHETIC_DEMAND_RETENTION_HOST_IO_ONLY",
                manifest_sha256=manifest_sha, cases=cases,
                physical_disk_io="NOT_MEASURED", os_page_cache="UNCONTROLLED",
                native_inference="NOT_RUN", gpu="NOT_RUN", latency="NOT_MEASURED",
                cache_scope="one pinned synthetic route / descriptor lifetime")


def compact(result):
    """Retain scalar receipts and reproducible hashes of the raw per-row data."""
    cases = []
    for case in result["cases"]:
        modes = {}
        for run in case["trials"][0]["runs"]:
            modes[run["mode"]] = {k: v for k, v in run.items() if k != "rows"}
            modes[run["mode"]]["rows_sha256"] = digest(canonical(run["rows"]))
        cases.append({k: v for k, v in case.items() if k != "trials"} | {
            "modes": modes,
            "trials": [{"order": t["order"], "runs_sha256": digest(canonical(t["runs"]))}
                       for t in case["trials"]],
        })
    return {k: v for k, v in result.items() if k != "cases"} | {
        "cases": cases, "raw_canonical_sha256": digest(canonical(result)),
    }


if __name__ == "__main__":
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--summary", action="store_true", help="scalar receipts + full ledger digest")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as d:
        result = execute(Path(d))
        print(canonical(compact(result) if args.summary else result).decode())
