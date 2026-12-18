# Research Brief — Speculative Decoding: Draft-Model Speedup Differs by Workload

**Date**: 2026-12-09
**Source**: Techwithray Facebook reel, "How does a tiny AI make a big one five times faster?", posted Dec 9, 2026. Reel: https://www.facebook.com/reel/1016867011472330 (Part 4 of 5, "Local AI, explained").
**Target**: External datapoint for GG-CORE's speculative decoding work (`adaptive_speculative`, feature F-61).
**Scope**: Draft-model speculative decoding only. No GG-CORE code measured here.

---

## Executive Summary

A creator-run test of draft-model speculative decoding: a Qwen 3.8 27B target model paired with a DFlash2 draft model, run on a single Nvidia DGX Spark through the creator's Ownlight app. Two workloads, very different results. Code (a snake game): 12 to 62 tokens per second, about 5x faster, 4 minutes down to 52 seconds. Plain writing: 12.5 to 23 tokens per second, about 1.8x. The mechanism, as described in the reel: the small draft model guesses the next few tokens, the big model verifies all guesses at once, keeps the ones it agrees with, and fixes the first miss.

## Findings

### F1 — Speedup is workload-dependent, not a single number

Code is far easier for a draft model to predict than prose. The 5x figure belongs to the code workload; the writing workload got under 2x on the same setup. Acceptance rate is the lever, not raw draft speed. Any speedup claim for speculative decoding should be stated per workload type.

### F2 — Relevance to GG-CORE: tuning signal, not an architecture change

GG-CORE retired speculative v1 and v2 on July 31, 2026 (B-21b-1, B-21b-2); `adaptive_speculative` is the sole speculative executor. This datapoint does not reopen that decision. It informs tuning: acceptance should be measured and adapted per workload type, since a draft that pays off on code may barely pay off on prose.

### F3 — Limits of this evidence

One creator run, not a controlled benchmark. One model pair, one machine, two workloads, no error bars, no GG-CORE measurement. Do not cite the 5x figure as a GG-CORE result. The reel's follow-up part is about first-token latency on Mac and is not covered here.

## Recommendations

1. When the next perf pass runs, measure `adaptive_speculative` acceptance rate and effective speedup separately for code and prose workloads.
2. Consider draft-model selection or speculation depth keyed to workload predictability: deeper speculation where acceptance is high, shallower where it is not.
3. No code change is implied by this brief.

---

_Research brief only. External datapoint saved for the adaptive speculation tuning record._
