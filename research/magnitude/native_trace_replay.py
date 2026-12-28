#!/usr/bin/env python3
"""Strict offline adapter for single-sequence, token-major decode route traces.

This is a research receipt, not a native collector, proof of trace provenance,
static placement selector, or performance timing instrument. It deliberately
refuses unequal tier byte layouts, prefill, and multi-sequence schedules until
the accounting model supports them.
"""
from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
import re

from expert_replay import Step, run
from capacity_envelope import envelope

SCHEMA = "ggcore-expert-route-v1"
MAX_BYTES = 32 * 1024 * 1024
MAX_EXTENTS = 65536
MAX_ROWS = 200000
MAX_BUDGET = (1 << 63) - 1
POLICIES = ("static", "lru", "lfu", "lru_ram_prefetch", "lru_ssd_prefetch",
            "lru_ram_guarded", "lru_ssd_guarded")


def require(condition, code):
    if not condition:
        raise ValueError(code)


def keys(doc, fields):
    require(type(doc) is dict and set(doc) == set(fields), "unexpected-fields")


def integer(value, lo, hi):
    require(type(value) is int and lo <= value <= hi, "invalid-integer")
    return value


def digest(raw):
    return hashlib.sha256(raw).hexdigest()


def hex_pin(value, digits):
    require(type(value) is str and re.fullmatch("[0-9a-f]" + "{" + str(digits) + "}", value),
            "invalid-pin")
    return value


def strict_pairs(pairs):
    obj = {}
    for k, v in pairs:
        require(k not in obj, "duplicate-key")
        obj[k] = v
    return obj


def reject_constant(_value):
    raise ValueError("nonfinite-json")


def layout_digest(extents):
    return digest(json.dumps(extents, sort_keys=True, separators=(",", ":")).encode())


def parse_layout(extents):
    require(type(extents) is list and 1 <= len(extents) <= MAX_EXTENTS, "invalid-layout-size")
    sizes, last = {}, (-1, -1)
    for row in extents:
        keys(row, ("layer", "expert", "storage_bytes", "host_bytes", "device_bytes"))
        k = (integer(row["layer"], 0, 511), integer(row["expert"], 0, 65535))
        require(k > last, "unsorted-or-duplicate-extent")
        last = k
        n = integer(row["storage_bytes"], 1, MAX_BUDGET)
        host = integer(row["host_bytes"], 1, MAX_BUDGET)
        device = integer(row["device_bytes"], 1, MAX_BUDGET)
        require(n == host == device, "unequal-tier-bytes-unsupported")
        sizes[k] = n
    return sizes


def parse_steps(rows, sizes):
    require(type(rows) is list and 1 <= len(rows) <= MAX_ROWS, "invalid-route-size")
    layers = sorted({k[0] for k in sizes})
    # The replay ages at ordinal layer 0. Preserve raw IDs in the receipt and
    # remap layers bijectively, so hybrid models with gaps are not mis-aged.
    mapping = {layer: ordinal for ordinal, layer in enumerate(layers)}
    require(len(rows) % len(layers) == 0, "incomplete-position")
    steps, top_k = [], {}
    for i, row in enumerate(rows):
        keys(row, ("position", "layer", "experts"))
        position = integer(row["position"], 0, MAX_ROWS)
        layer = integer(row["layer"], 0, 511)
        require(position == i // len(layers) and layer == layers[i % len(layers)],
                "noncanonical-or-incomplete-route")
        chosen = row["experts"]
        require(type(chosen) is list and 1 <= len(chosen) <= 64, "invalid-route-width")
        ids = [integer(e, 0, 65535) for e in chosen]
        require(len(set(ids)) == len(ids), "duplicate-expert-choice")
        require(all((layer, e) in sizes for e in ids), "unknown-expert")
        top_k.setdefault(layer, len(ids))
        require(len(ids) == top_k[layer], "inconsistent-route-width")
        steps.append(Step(position, mapping[layer], tuple((mapping[layer], e) for e in ids)))
    mapped = {(mapping[l], e): n for (l, e), n in sizes.items()}
    return steps, mapped, layers


def parse_trace(raw, expected_digest):
    require(len(raw) <= MAX_BYTES, "trace-too-large")
    require(digest(raw) == hex_pin(expected_digest, 64), "trace-pin-mismatch")
    try:
        doc = json.loads(raw.decode("utf-8"), object_pairs_hook=strict_pairs,
                         parse_constant=reject_constant)
    except (UnicodeError, RecursionError) as exc:
        raise ValueError("invalid-trace-json") from exc
    keys(doc, ("schema", "origin_claim", "schedule", "source_commit", "binary_sha256",
               "model_sha256", "fixture_sha256", "layout_sha256", "extents", "routes"))
    require(doc["schema"] == SCHEMA, "unsupported-schema")
    require(doc["origin_claim"] in ("synthetic_fixture", "native_observation"), "invalid-origin")
    require(doc["schedule"] == "single_sequence_token_major_decode", "unsupported-schedule")
    hex_pin(doc["source_commit"], 40)
    for key in ("binary_sha256", "model_sha256", "fixture_sha256", "layout_sha256"):
        hex_pin(doc[key], 64)
    sizes = parse_layout(doc["extents"])
    require(layout_digest(doc["extents"]) == doc["layout_sha256"], "layout-pin-mismatch")
    steps, mapped, layers = parse_steps(doc["routes"], sizes)
    return doc, steps, mapped, layers


def evaluate(raw, expected_digest, gpu, host, stage, calibration):
    doc, steps, sizes, layers = parse_trace(raw, expected_digest)
    integer(gpu, 1, MAX_BUDGET)
    integer(host, 1, MAX_BUDGET)
    integer(stage, 0, min(gpu, host))
    positions = steps[-1].token + 1
    integer(calibration, 1, positions - 1)
    # Logical counters alone can describe non-executable traffic. Preserve
    # them, but bind each policy to its declared necessary payload envelope.
    envelopes = {
        "demand_only": envelope(sizes, steps, gpu, host, 0),
        "speculative_reserved": envelope(sizes, steps, gpu, host, stage),
    }
    results = {policy: run(sizes, steps, policy, gpu, host, stage, calibration)
               for policy in POLICIES}
    for policy, result in results.items():
        result["capacity_envelope"] = ("speculative_reserved" if
                                       policy.endswith(("prefetch", "guarded"))
                                       else "demand_only")
    require(len({r["route_sha256"] for r in results.values()}) == 1, "route-parity-failed")
    require(len({r["choices"] for r in results.values()}) == 1, "choice-parity-failed")
    return {"classification": "ROUTE_TRACE_LOGICAL_REPLAY_ONLY",
            "origin_claim": doc["origin_claim"], "native_provenance": "NOT_VERIFIED",
            "trace_sha256": expected_digest, "source_commit": doc["source_commit"],
            "binary_sha256": doc["binary_sha256"], "model_sha256": doc["model_sha256"],
            "fixture_sha256": doc["fixture_sha256"], "layout_sha256": doc["layout_sha256"],
            "schedule": doc["schedule"], "raw_layers_in_ordinal_order": layers,
            "positions": positions, "calibration_positions": calibration,
            "gpu_expert_budget_bytes": gpu, "host_expert_budget_bytes": host,
            "staging_budget_each_domain_bytes": stage, "policies": results,
            "capacity_envelopes": envelopes,
            "not_proven": ["artifact_custody", "native_route_capture", "numerical_equivalence",
                           "physical_io", "gpu_execution", "latency", "native_fit", "inference_qualification"]}


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--trace", type=Path, required=True)
    p.add_argument("--trace-sha256", required=True)
    p.add_argument("--gpu-bytes", type=int, required=True)
    p.add_argument("--host-bytes", type=int, required=True)
    p.add_argument("--stage-bytes", type=int, required=True)
    p.add_argument("--calibration-positions", type=int, required=True)
    p.add_argument("--out", type=Path, required=True)
    a = p.parse_args(argv)
    try:
        with a.trace.open("rb") as stream:
            raw = stream.read(MAX_BYTES + 1)
        result = evaluate(raw, a.trace_sha256, a.gpu_bytes, a.host_bytes,
                          a.stage_bytes, a.calibration_positions)
        # An invalid trace leaves no result, and an existing file (including
        # the trace itself or its hardlink) is never overwritten.
        with a.out.open("x", encoding="utf-8", newline="\n") as stream:
            stream.write(json.dumps(result, indent=2, sort_keys=True) + "\n")
    except (ValueError, OSError):
        # Do not echo paths, inputs, or raw JSON fields.
        print("FAIL: trace, budget or fresh output invalid")
        return 1
    print("PASS: logical route replay only")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
