"""Exercise real packed-range reads on a pinned synthetic top-k route.

No model/GPU, device traffic, timing qualification or future-route oracle.
"""
from __future__ import annotations

import hashlib
import json
import struct
import tempfile
from dataclasses import asdict
from pathlib import Path
from time import perf_counter_ns

from native_trace_replay import digest, layout_digest, parse_trace, require
from packed_transfer import PACK_NAME, SCHEMA, PackedExpertTransfers, parse_manifest

SIZE = 64 << 10
CHUNK = 16 << 10
LAYERS = (0, 3)  # Raw layer IDs, including a hybrid-model gap.
CHOICES = 4
RESIDENT = 4 * SIZE
RESERVE = 2 * SIZE
IDLE_STEPS = 10
MAX_ROUTE_ROWS = 512


def payload(key):
    return hashlib.shake_256(f"ggcore-synthetic-packed-v1:{key}".encode()).digest(SIZE)


def canonical(doc):
    return json.dumps(doc, sort_keys=True, separators=(",", ":")).encode()


def create_fixture(directory: Path):
    """Only deterministic synthetic bytes; no real model or prompt material."""
    ranges = []
    with (directory / PACK_NAME).open("xb") as stream:
        stream.write(b"SYNTHETIC-PACK-v1\x00")
        for layer in LAYERS:
            for expert in range(CHOICES):
                data = payload((layer, expert))
                offset = stream.tell()
                stream.write(data)
                ranges.append(dict(layer=layer, expert=expert, offset=offset,
                                   size=len(data), sha256=digest(data)))
                stream.write(b"padding\x00")
        pack_bytes = stream.tell()
    manifest = canonical(dict(schema=SCHEMA, pack_bytes=pack_bytes, ranges=ranges))
    extents = [dict(layer=r["layer"], expert=r["expert"], storage_bytes=r["size"],
                    host_bytes=r["size"], device_bytes=r["size"]) for r in ranges]
    # A mixture of repeated and shifted ordered top-k choices.
    patterns = (((0, 1), (2, 3)), ((0, 1), (2, 3)), ((1, 2), (3, 0)),
                ((1, 2), (0, 3)), ((2, 3), (1, 0)), ((2, 3), (1, 0)))
    routes = [dict(position=i, layer=layer, experts=list(p[j]))
              for i, p in enumerate(patterns) for j, layer in enumerate(LAYERS)]
    trace = canonical(dict(schema="ggcore-expert-route-v1", origin_claim="synthetic_fixture",
        schedule="single_sequence_token_major_decode", source_commit="0"*40,
        binary_sha256="0"*64, model_sha256="0"*64, fixture_sha256=digest(manifest),
        layout_sha256=layout_digest(extents), extents=extents, routes=routes))
    return manifest, trace


def check_inputs(manifest, manifest_sha, trace, trace_sha, resident):
    _, ranges = parse_manifest(manifest, manifest_sha)
    doc, _, _, _ = parse_trace(trace, trace_sha)
    require(doc["origin_claim"] == "synthetic_fixture", "native-trace-not-admitted")
    require(doc["fixture_sha256"] == manifest_sha, "fixture-pack-pin")
    require(len(doc["routes"]) <= MAX_ROUTE_ROWS, "route-lab-size")
    require({(r["layer"], r["expert"]): r["storage_bytes"] for r in doc["extents"]}
            == {k: r.extent.size for k, r in ranges.items()}, "trace-pack-layout-mismatch")
    # We consume an entire ordered top-k row together. Do not silently assume
    # native serial execution or allow over-cap prefill before admission.
    require(all(sum(ranges[(r["layer"], e)].extent.size for e in r["experts"]) <= resident
                for r in doc["routes"]), "whole-topk-over-resident-budget")
    return doc["routes"]


def row_digest_from_fixture(row):
    h = hashlib.sha256()
    for e in row["experts"]:
        key = row["layer"], e
        data = payload(key)
        h.update(struct.pack("<HHQ", *key, len(data)))
        h.update(data)
    return h.hexdigest()


def run_policy(directory, manifest, manifest_sha, trace, trace_sha, *, speculate,
               resident=RESIDENT, stage=CHUNK, chunk=CHUNK,
               reserve=RESERVE, idle_steps=IDLE_STEPS):
    require(type(speculate) is bool and type(idle_steps) is int
            and 0 <= idle_steps <= 512, "idle-step-budget")
    rows = check_inputs(manifest, manifest_sha, trace, trace_sha, resident)
    history, receipts = {}, []
    demand_bytes = demand_ready_steps = idle_work = 0
    hit_rows = []
    start = perf_counter_ns()
    with PackedExpertTransfers(directory, manifest, manifest_sha,
                               resident_bytes=resident, stage_bytes=stage,
                               chunk_bytes=chunk, demand_reserve=reserve if speculate else 0) as lab:
        for row in rows:
            layer = row["layer"]
            pref = []
            # Use only previously observed completed row for this raw layer.
            # No route lookahead; finite cooperative idle steps, no overlap.
            if speculate and layer in history:
                pref = [lab.submit(k, demand=False) for k in history[layer]]
                for _ in range(idle_steps):
                    if not lab.step():
                        break
                    idle_work += 1
            wanted = tuple((layer, e) for e in row["experts"])
            before = lab.stats.demand_cache_hits
            demands = [lab.submit(k) for k in wanted]
            hit_rows.append(lab.stats.demand_cache_hits - before)
            # Once route is revealed discard queued wrong guesses. An active
            # wrong guess is preempted by the scheduler at the next demand step.
            for ticket in pref:
                if ticket.key not in wanted and ticket.status == "queued":
                    lab.cancel(ticket)
            while any(t.status in ("queued", "active") for t in demands):
                require(lab.step(), "demand-stalled")
                demand_ready_steps += 1
            require(all(t.status == "resident" for t in demands), "demand-not-ready")
            receipts.append(lab.consume_topk(wanted))
            demand_bytes += sum(lab.extents[k].size for k in wanted)
            history[layer] = wanted  # Observe current route only after consumption.
            for ticket in pref:
                if ticket.status in ("queued", "active"):
                    lab.cancel(ticket)
                if ticket.key not in wanted:
                    lab.release(ticket.key)
            for key in wanted:
                require(lab.release(key), "demand-release-failed")
            require(lab.reserved_bytes == lab.stage_bytes == lab.resident_bytes == 0,
                    "row-leaked-payload")
        stats = asdict(lab.stats)
        final = [lab.resident_bytes, lab.reserved_bytes, lab.stage_bytes]
    return dict(speculate=speculate, route_rows=len(rows), route_payload_bytes=demand_bytes,
                route_consumer_sha256=digest(canonical(receipts)),
                demand_hits_per_row=hit_rows, idle_work_steps=idle_work,
                demand_ready_steps=demand_ready_steps, transfer=stats,
                final_resident_reserved_stage=final, wall_ns=perf_counter_ns()-start)


def execute(directory):
    manifest, trace = create_fixture(directory)
    manifest_sha, trace_sha = digest(manifest), digest(trace)
    rows = check_inputs(manifest, manifest_sha, trace, trace_sha, RESIDENT)
    # Independent synthetic oracle: generate expected bytes directly without
    # packed storage, transfer scheduler, residency or prefetch.
    expected = digest(canonical([row_digest_from_fixture(r) for r in rows]))
    pairs = []
    for order in ((False, True), (True, False)):
        runs = [run_policy(directory, manifest, manifest_sha, trace, trace_sha, speculate=x)
                for x in order]
        require(all(r["route_consumer_sha256"] == expected for r in runs), "route-content-parity")
        pairs.append(dict(order=list(order), runs=runs))
    return dict(classification="SYNTHETIC_PACKED_ROUTE_HOST_IO_ONLY",
                manifest_sha256=manifest_sha, trace_sha256=trace_sha,
                synthetic_expected_consumer_sha256=expected, pack_bytes=(directory/PACK_NAME).stat().st_size,
                model_gpu_device_proof="NOT_RUN", physical_disk_io="NOT_MEASURED",
                os_page_cache="UNCONTROLLED", overlapping_compute="NOT_RUN",
                native_performance="NOT_QUALIFIED", pairs=pairs)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        print(json.dumps(execute(Path(d)), indent=2, sort_keys=True))
