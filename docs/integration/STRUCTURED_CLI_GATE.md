# Structured installed-binary gate (#315)

Run only in a dedicated offline qualification allocation with the packaged CLI,
hash-pinned model and approved journey spec:

```sh
python scripts/qualification/structured_cli_gate.py --spec /path/to/journey.json --receipt /path/to/structured-receipt.json
```

The spec must use an isolated daemon state directory and an approved GGUF
fixture capable of the two exact tool-intent branches. The gate starts and
stops its own daemon with a fresh endpoint/token. No tool is executed. Positive
cells check actual generated JSON, not only schema validity; both proposal
and no-tool responses must match the requested outcome. Negative cells
require exit 1, empty stdout and the single expected protocol diagnostic for
the requested case. Connection failure, timeout and unrelated refusals fail.
The CLI redacts handshake errors, so those cases demonstrate handshake
refusal with the supplied inputs without attributing an internal cause.

The one-token cell requires an explicit `TokenLimit` CLI refusal and empty
stdout. The native decoder emits the reserved `structured_output_token_limit`
reason only after consuming the requested output budget without EOG and
with strictly more context space available. Equal limits are ambiguous.
The wire keeps its existing `ExecutionFailed` code and refusal shape. Only
the exact reserved reason paired with that code selects the fixed CLI diagnostic.
Cancellation and deadline checks take precedence. Partial output is discarded.

A generic `ExecutionFailed` result still records `REVIEW:generic-execution-failure`
and makes the gate INCOMPLETE unless a failure takes priority. Earlier binaries
cannot establish the new reason. Pin a fresh build before native acceptance.

The final positive cell checks that refusals have not broken service.
Source and binary identities and the model hash are recorded; output text
is not retained in the receipt. The original 18-step journey is unchanged.

The harness tests are not native inference evidence. This gate does not
measure cancellation latency, peak memory, concurrent cancellation, or
security egress filtering, and does not replace their existing requirements.
Run against the recovered qualified source plus explicitly recorded successor
changes. No real-model run or admission claimed by adding this runner.
