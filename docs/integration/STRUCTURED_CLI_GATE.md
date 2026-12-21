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

The one-token request may return generic `ExecutionFailed`. Several worker
failures share that code. The cell records `REVIEW:generic-execution-failure`
and the overall result stays INCOMPLETE unless another failure takes priority.
The current CLI cannot independently prove token exhaustion. Do not rerun
the same binary to clear this condition. Require a distinct typed outcome
or independently correlated finish evidence before qualifying that cell.

The final positive cell checks that refusals have not broken service.
Source and binary identities and the model hash are recorded; output text
is not retained in the receipt. The original 18-step journey is unchanged.

The harness tests are not native inference evidence. This gate does not
measure cancellation latency, peak memory, concurrent cancellation, or
security egress filtering, and does not replace their existing requirements.
Run against the recovered qualified source plus explicitly recorded successor
changes. No real-model run or admission claimed by adding this runner.
