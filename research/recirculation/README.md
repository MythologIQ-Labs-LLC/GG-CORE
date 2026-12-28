# Fixed recirculation: model-free reference (#333)

This is a standalone **toy tensor-level experiment**, not a GG-CORE backend,
a model dependency admission, or a reproduction/qualification of the paper's
models. No GG-CORE production paths or workflows are changed.

## Evidence and scope

The mathematical inspiration is Mozer, Siddiqui, Sawyer, Sanyal and Liu,
*Recirculation*, arXiv:2608.17981 ([v3, 2026-09-28](https://arxiv.org/abs/2608.17981v3)).
The primary full text was not directly retrievable in this execution
environment. The indexed literature summaries, [AlphaXiv's v1 discussion](https://www.alphaxiv.org/abs/2608.17981v1),
and [the independent recursive-transformer primer](https://aman.ai/primers/ai/recursive-transformers/)
corroborate the mathematical pattern of norm matching, fixed weighted residual
mixing, first-pass readout, and replay of an earlier token's upper layers for
subsequent tokens. The independent [looping-language-models discussion](https://samanvya.dev/blog/looping-small-language-models)
also describes a first-pass prediction followed by a replay updating that
token's cached state. These sources support the limited pattern tested here,
not exact source-version, layer-indexing, model/cache or numerical parity.
[ModelCloud/Recirculation](https://github.com/ModelCloud/Recirculation) is an
independent implementation lead; its exact revision, license and empirical
results are not verified or adopted here.

This implementation was written from the corroborated mathematical ideas,
without copying paper text or published implementation code. The paper's
license was reported as CC BY-NC-SA 4.0 in the earlier issue source review;
independent primary license confirmation and reference-code licensing still
remain gates before any reuse/adoption.

## Toy schedule

For an already processed token at position t, let d and s be the destination
and deeper source post-layer residuals from that token's first traversal,
and let a and b be fixed mixing coefficients (here nonnegative). The
feedback injection is:

    mixed = b * d + a * (norm(d) / norm(s)) * s

Norm is Euclidean. The reference uses scale-aware normalization, refusing
non-finite inputs/results and an undefined nonzero-alpha zero-source
normalization. Alpha=0 bypasses the normalization, and beta=1 then returns
the baseline input exactly. The zero-destination case with a nonzero source
has zero matched feedback.

1. In a serial, frozen single-head toy attention stack, process the current
   token using only finalized older cache slots and its own prospective slot.
2. Produce its first-pass readout (a synthetic final residual, not logits).
3. Mix first-traversal output residuals from two configured zero-based
   post-layer indices, with source strictly above destination.
4. Replay the same token position from the mixed destination residual
   through the remaining layers. Replace its prospective upper-layer
   key/value entries, retaining destination and lower-layer entries.
5. Publish the complete new cache atomically. The subsequent token sees the
   replayed entry for t, not a duplicated slot or t's second-pass readout.

Serial replay here is a topologically ordered toy schedule, not a simulation
of the optimized overlapping inter-token decode schedule. Attention and
cache structure are intentionally simple and neither Gemma-specific nor
applicable to hybrid attention without separate work. No trained weights,
tokenizer, context benchmark, model download, GPU, or model performance claim
is present. Single-thread sequence handles reject duplicate active IDs,
crossed IDs, stale/duplicate/gapped cursor positions and closed handles.
They are independent in serial interleaved use; thread safety is not modeled.

## Verification

Run in this directory with existing Python 3.10+ and NumPy (no dependencies
were installed for this experiment):

    PYTHONDONTWRITEBYTECODE=1 python -m unittest -v

The six deterministic regression cases cover norm matching and zero-source
behavior; exact disabled/zero-feedback baseline parity (readouts and cache,
zero numerical tolerance); same-position replacement and correct post-layer
injection; no duplicate slots and changed later-token readout; interleaved
sequence/prefix isolation; exact position/boundary controls, diagnostic copy
isolation and atomic rejection on malformed or overflow input. Tests use
small fixed, seeded random weights and hand-selected synthetic vectors.

Evidence obtained in the cloud scratch executor: Python 3.12.16 / NumPy 2.3.5
with six tests passing. The user
need not run them locally. This establishes only the toy tensor contract.
Before the issue can close, independently obtain and verify the primary
paper/rights and any public artifacts; validate a schedule/index mapping
against a pinned real model; qualify matched normal-BOS and diagnostic
omitted-BOS quality, cost, hardware and lifecycle metrics; independently
review any native graph/backend feasibility; and record a bounded verdict.
