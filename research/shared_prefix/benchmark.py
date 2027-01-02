"""Bounded same-prefix synthetic comparison; raw paired samples, not native proof."""
from __future__ import annotations

import hashlib
import json
import os
import platform
import statistics
import sys
from time import perf_counter_ns

# Configure before importing NumPy. No dependency installation.
os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")
if os.environ["OPENBLAS_NUM_THREADS"] != "1":
    raise SystemExit("require OPENBLAS_NUM_THREADS=1")
os.environ.setdefault("OMP_NUM_THREADS", "1")
if hasattr(os, "sched_getaffinity"):
    cpu = min(os.sched_getaffinity(0))
    os.sched_setaffinity(0, {cpu})
    affinity = sorted(os.sched_getaffinity(0))
else:
    affinity = None

import numpy as np
from shared_attention import dense_reference, grouped_full, grouped_blocked

TRIALS, DIM, TILE = 24, 128, 256
SEED = 20270102
CASES = ((1,3072,128), (4,512,128), (8,3072,128), (16,3072,128),
         (8,0,128), (8,128,128))
RTOL, ATOL = 3e-4, 2e-6


def input_digest(arrays, lengths):
    h=hashlib.sha256()
    h.update(repr(lengths).encode("ascii"))
    for a in arrays:
        h.update(repr(a.shape).encode("ascii"))
        h.update(a.tobytes())
    return h.hexdigest()


def timed(f, arrays, lengths):
    start=perf_counter_ns()
    value=f(*arrays,lengths)
    return value, perf_counter_ns()-start


def run_case(index,b,p,t):
    rng=np.random.default_rng(SEED+index)
    arrays=tuple(rng.normal(size=s).astype(np.float32) for s in
                 ((b,DIM),(p,DIM),(p,DIM),(b,t,DIM),(b,t,DIM)))
    lengths=tuple([t]*b)
    ref=dense_reference(*arrays,lengths)
    methods={"full":grouped_full, "blocked":lambda *a: grouped_blocked(*a,tile=TILE)}
    for f in methods.values():
        for _ in range(3):
            np.testing.assert_allclose(f(*arrays,lengths),ref,atol=ATOL,rtol=RTOL)
    rows=[]
    for i in range(TRIALS):
        order=("full","blocked") if i%2==0 else ("blocked","full")
        raw={}
        for key in order:
            value,ns=timed(methods[key],arrays,lengths)
            # Timing includes identical finite input checks, excludes oracle.
            np.testing.assert_allclose(value,ref,atol=ATOL,rtol=RTOL)
            raw[key]={"ns":ns,"max_abs_error":float(np.max(np.abs(value-ref)))}
        rows.append({"order":list(order),**raw})
    ratios=np.array([r["blocked"]["ns"]/r["full"]["ns"] for r in rows])
    rng=np.random.default_rng(SEED+1000+index)
    boot=np.median(rng.choice(ratios,(2000,TRIALS),replace=True),axis=1)
    explicit_full=b*(p+t)*4
    explicit_tile=b*min(TILE,max(p,t))*4
    kv_shared=2*DIM*4*(p+b*t)
    kv_duplicate=2*DIM*4*b*(p+t)
    return dict(streams=b,prefix_tokens=p,tail_tokens=t,head_dim=DIM,tile=TILE,
                input_sha256=input_digest(arrays,lengths),
                shared_kv_payload_bytes=kv_shared,duplicated_kv_payload_bytes=kv_duplicate,
                largest_explicit_full_score_matrix_bytes=explicit_full,
                largest_explicit_block_score_matrix_bytes=explicit_tile,
                median_full_ns=statistics.median(r["full"]["ns"] for r in rows),
                median_blocked_ns=statistics.median(r["blocked"]["ns"] for r in rows),
                median_paired_ratio=float(np.median(ratios)),
                exploratory_bootstrap_paired_median_95=[float(x) for x in np.quantile(boot,[.025,.975])],
                max_absolute_error_full=max(r["full"]["max_abs_error"] for r in rows),
                max_absolute_error_blocked=max(r["blocked"]["max_abs_error"] for r in rows),
                raw_trials=rows)


def execute():
    try:
        from threadpoolctl import threadpool_info  # optional observer, not a requirement
    except ImportError:
        pools="NOT_OBSERVED"
    else:
        pools=[{k:x.get(k) for k in ("user_api","internal_api","version","num_threads","architecture")}
               for x in threadpool_info()]
        if any(x["user_api"]=="blas" and x["num_threads"]!=1 for x in pools):
            raise RuntimeError("BLAS thread count not one")
    return dict(classification="SYNTHETIC_SINGLE_HEAD_CPU_ARRAYS_ONLY",seed=SEED,
                python=platform.python_version(),numpy=np.__version__,machine=platform.machine(),
                platform=platform.system(),affinity=affinity,blas_observation=pools,
                trial_count=TRIALS,rtol=RTOL,atol=ATOL,
                timing="perf_counter_ns; input validation included; setup/oracle excluded",
                memory="explicit array dimensions only; no RSS/allocator/VRAM measurement",
                native_model="NOT_RUN",native_security="NOT_RUN",native_performance="NOT_QUALIFIED",
                cases=[run_case(i,*c) for i,c in enumerate(CASES)])


if __name__=="__main__":
    print(json.dumps(execute(),sort_keys=True,separators=(",",":")))
