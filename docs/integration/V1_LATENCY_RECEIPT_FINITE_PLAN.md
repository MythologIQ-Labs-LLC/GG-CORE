# #50: finite, bounded pinned latency receipt inputs

Baseline 7803098a4263e5001bcac03add30ce027fde920a. L2 offline evidence-parser logic; no runtime or authorization change.

## Defect and scope

The merged #309 comparison parses with parse_constant rejection but ordinary JSON exponent forms such as 1e999 and -1e999 convert to nonfinite Python floats. json.dumps(sort_keys=True) emits Infinity by default. A separately pinned document and matching metadata can therefore produce PIN_MATCH_ONLY despite nonfinite JSON numbers. Local Python primitive reproduction confirmed this behavior. The CLI bounds file reads, but direct compare(raw, pin) hashes arbitrary-length receipt bytes before any size check. No actual runtime trust or execution is granted by this utility; this is evidence-input correctness.

## Blueprint

- In scripts/pinned_latency_receipt.py add a small finite_float JSON parse hook, using math.isfinite to reject overflowed exponent conversions anywhere in both receipt and pin. Preserve duplicate-key and constant rejection. Do not restrict otherwise valid finite numbers, unknown metadata fields, or approved cohort schemas.
- Apply MAX_LINE_BYTES to strict_object input and compare raw bytes before hashing. CLI continues to bound reads. Direct caller pin remains an in-memory object, not a bounded serialized file; metadata comparison uses json.dumps(..., allow_nan=False) on both objects to reject programmatically supplied nonfinite metadata.
- Preserve PIN_MATCH_ONLY and false evidence_attested/execution_authorized, privacy-safe CLI errors, pinned byte digest, source/model/binary/prompt identity checks, duration/sample validation and descriptive quantile. No claim of exact decimal arithmetic or proof of installed model or sandbox state. No dependencies, network, IPC, native runtime, model acquisition, filesystem authority or CI workflow changes.
- Add synthetic controls for positive/negative exponent overflow anywhere including matched nested host/request metadata and ignored receipt fields, direct nonfinite pin, finite exponent positive case, size-bound parser/direct compare, and CLI failure with no stdout and generic stderr. Existing tests must pass. Keep functions <=40 lines, files <=250 lines and nesting <=3.
- Existing cross-platform Rust workflow invokes test_pinned_latency_receipt.py. Exact-head test logs, code review, security review and integration gate required. No native test is represented by synthetic evidence; #50 remains open for trusted actual lifecycle binding.
- Do not touch Claude's six existing branches. Isolated branch audit/ledger entry must be reconciled in actual integration order if #312 also appends to the same predecessor; never rewrite main's historical entries or claim an independently executed local tribunal.

