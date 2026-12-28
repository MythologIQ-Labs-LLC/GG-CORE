#!/usr/bin/env python3
"""Synthetic file-read lab. JSON output is not a native performance receipt."""
from __future__ import annotations

import hashlib
import json
import tempfile
from dataclasses import asdict
from pathlib import Path
from time import perf_counter_ns

from file_transfer_scheduler import ExpertTransfers
from transfer_io import Extent, filename

SIZE = 256 << 10
KEYS = ((0, 0), (0, 1), (0, 2))
CHUNK = 16 << 10


def create_fixture(root: Path) -> dict:
    extents = {}
    for key in KEYS:
        # Deterministic synthetic bytes; no model weights or prompts.
        block = hashlib.sha256(repr(key).encode()).digest()
        payload = block * (SIZE // len(block))
        (root / filename(key)).write_bytes(payload)
        extents[key] = Extent(len(payload), hashlib.sha256(payload).hexdigest())
    return extents


def exercise(root: Path, extents: dict, speculative: bool) -> dict:
    """Same demand route; one deliberately wrong and one useful prefetch."""
    start_ns = perf_counter_ns()
    demanded = []
    with ExpertTransfers(root, extents, resident_bytes=3 * SIZE, stage_bytes=CHUNK,
                         chunk_bytes=CHUNK, demand_reserve=SIZE) as lab:
        if speculative:
            wrong = lab.submit(KEYS[2], demand=False)
            lab.step()
        first = lab.submit(KEYS[0])
        lab.run()
        if first.status != "resident":
            raise RuntimeError("first demand not resident")
        demanded.append(lab.resident_sha256(first.key))
        if speculative:
            if wrong.status != "preempted":
                raise RuntimeError("expected demand preemption")
            useful = lab.submit(KEYS[1], demand=False)
            lab.run()
            if useful.status != "resident":
                raise RuntimeError("expected useful prefetch to complete")
        second = lab.submit(KEYS[1])
        lab.run()
        if second.status != "resident":
            raise RuntimeError("second demand not resident")
        demanded.append(lab.resident_sha256(second.key))
        lab.release(first.key)
        lab.release(second.key)
        counters = asdict(lab.stats)
        final = {"resident_bytes": lab.resident_bytes,
                 "reservation_bytes": lab.reserved_bytes,
                 "stage_bytes": lab.stage_bytes}
    return {"route": [list(k) for k in KEYS[:2]], "digests": demanded,
            "elapsed_ns": perf_counter_ns() - start_ns, "counters": counters,
            "final_payload_bytes": final}


def main():
    with tempfile.TemporaryDirectory() as directory:
        root = Path(directory)
        extents = create_fixture(root)
        # Alternate order in two trials. OS page cache is not controlled.
        runs = []
        for pair in (("demand_only", "speculative"), ("speculative", "demand_only")):
            outcomes = {name: exercise(root, extents, name == "speculative") for name in pair}
            if outcomes["demand_only"]["digests"] != outcomes["speculative"]["digests"]:
                raise RuntimeError("route integrity disagreement")
            runs.append({"order": list(pair), "measurements": outcomes})
        print(json.dumps({"schema": "ggcore-289-file-transfer-lab-v1",
                          "scope": "synthetic_os_file_read_and_copy_only",
                          "elapsed_cache_control": "none",
                          "native_gpu_or_model_claim": False,
                          "extent_bytes": SIZE, "chunk_bytes": CHUNK,
                          "runs": runs}, indent=2, sort_keys=True))


if __name__ == "__main__":
    main()
