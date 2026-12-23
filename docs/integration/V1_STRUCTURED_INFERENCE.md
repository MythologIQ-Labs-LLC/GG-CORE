# Structured inference and data-only tool intent (#315)

GG-CORE can constrain GGUF generation to a restricted JSON Schema and return only a complete, validated document. It can also return a data-only tool proposal chosen from a host-supplied manifest. This page describes the contract as implemented in source.

**Status (2026-12-23).** Implemented and integrated; not release-qualified. Recorded on #315:

- Windows x64 CPU, signed development build of `9e62e861`, installed from the offline package: the 12-cell CLI gate passed on Qwen2.5-0.5B, SmolLM2-360M and TinyLlama-1.1B (Q4_K_M), with the corrected refusal checker and the token-limit cell.
- Same build, `structured_measure.py`: peak commit above loaded idle was 30.7, 13.9 and 10.7 MiB on those three models against the 64 MiB scratch allowance, over two schemas and sequential requests. A caller saw the refusal a median 5.5 to 5.8 ms after writing a cancel and 8.1 to 10.4 ms past a 1500 ms deadline, each stop confirmed in the daemon's stop trace as inside native decode. The method reads with a 5 ms poll. These are observations on one host, not guaranteed bounds.
- Earlier evidence (hosted Windows at `28ef4147`, Linux in-tree at `467ced45`) predates the current source.

No installed run exists on Ubuntu or macOS. Nothing here is a frozen public support commitment.

## Schema contract

The schema compiler accepts a closed subset of JSON Schema and refuses everything else instead of ignoring it.

- The root is a closed object. Every object has `properties`, `required` listing every declared property exactly once, and `additionalProperties: false`.
- Supported value types: nested objects, arrays with `items`, `string` (optionally with `enum`), `integer`, `boolean` and `null`.
- Property names and enum literals: 1 to 64 bytes of ASCII letters, digits, underscore and hyphen. Enum literals must be unique.
- Integers are plain JSON integers of at most 18 digits. Floating-point encodings, including `1.0` and `-0`, are refused.
- Refused: other keywords, optional fields, general numbers, references, and unions other than the tool-intent form below.

| Limit | Value |
|-------|-------|
| Schema text | 16 KiB |
| Output document | 64 KiB |
| Schema depth (root is depth 0; array items sit one level below the array) | 6 |
| Schema nodes | 64 |
| Properties per object, members per enum | 16 |
| Output JSON nesting / entries per array or object | 16 / 256 |
| Output tokens (`MAX_STRUCTURED_OUTPUT_TOKENS`, used by the wire, queue, engine and native decoder) | 4096 |

The output validator is independent of the grammar. It rejects duplicate keys at every level (including escaped aliases such as `"a"`), trailing documents, unknown fields and mismatched values, and accepts any field order.

```sh
cargo run --example inspect_structured_contract -- schema.json             # print the GBNF
cargo run --example inspect_structured_contract -- schema.json output.json # validate a document
```

## Generated grammar

The compiler emits deterministic GBNF; arbitrary grammar text is never accepted from a caller.

- `root ::= node-0`: no whitespace before or after the document. Once the root closes, end-of-generation is the only legal token, so a model cannot spend its budget on trailing whitespace.
- Whitespace inside the document is bounded as in llama.cpp's `json.gbnf`: nothing, one space, or a newline followed by at most 20 spaces or tabs.
- `json-integer ::= "0" | "-"? [1-9] [0-9]{0,17}` (no negative zero).
- Arrays admit at most 256 entries, matching the validator.
- Object fields are emitted in alphabetical order, not declaration order. In a tool-intent union the `tool` discriminator comes first.

The grammar is not the only check. JSON strings may still contain characters that egress refuses (for example DEL or C1 controls, or lone surrogate escapes); those fail closed at validation or egress.

## Native decoding

`GgufGenerator::generate_structured_unfiltered` is crate-private and backend-only. It leases an existing prepared context, runs deterministic prefill with the usual stop checkpoints, and then decodes one token at a time:

1. The grammar sampler filters the candidate logits over the full vocabulary. Prompt tokens go only to the ordinary sampler, never to the grammar.
2. Non-EOG control tokens are masked before sampling. llama.cpp matches each candidate against its special-rendered text, so without this a token such as `<|im_start|>` could be accepted inside a JSON string. Emitted bytes are rendered the same way (`special = true`), so every byte the grammar checked is a byte the caller receives.
3. The ordinary sampling chain picks from the remaining finite candidates. An empty distribution fails the request.
4. Both samplers advance once with `try_accept`. A native sampler error fails the request closed instead of being discarded.

Only end-of-generation counts as completion. Cancellation, deadline, token or context exhaustion, byte overflow, invalid UTF-8 or a document that fails validation all return an error, never partial text.

## Scheduler and worker

Structured work uses a fourth lane of the shared request queue. It counts toward the one `max_pending` bound with the main, streaming and typed lanes, and the worker pool serves it round-robin. Lock order: main, streaming, typed, structured.

- A cancelled or expired request is skipped at dequeue, like the main lane: the caller receives an explicit failure and no inference starts. Shutdown seals the queue and answers every queued structured caller without starting work.
- The worker refuses to run unless both a security pipeline and resource limits are attached.
- It scans ingress, takes the canonical fence-aware model lease, and reserves the instance's working-memory estimate plus a provisional 64 MiB scratch allowance under the shared total, per-call and concurrency limits. The lease and the reservation stay inside the blocking task through egress. The 64 MiB is an accounting allowance, not a measured native bound.
- It emits the same stop trace (`gg_core::stop`, "worker released after stop"), request telemetry and model-registry statistics as the main generation path.

Egress fails closed on any intervention. The serialized document and every decoded key, string and number are passed through the configured output pipeline. A modification, redaction, disallowed control character, schema mismatch or more than 1024 visited JSON nodes refuses the request; rejected content is never returned and never repaired.

## Wire protocol

The frames are `structured_inference_request` and `structured_inference_response`, advertised as `structured_inference_v1` (and `tool_intent_v1`) in `handshake_ack.features` on GGUF builds. A validated session is mandatory even when legacy request authentication is relaxed: without one the server answers 401 and closes the connection. Requests share the connection's request IDs (409 on a duplicate active ID), cancellation, disconnect handling and deadline. Field rules, limits and error codes are in [IPC_PROTOCOL_SCHEMA.md](../IPC_PROTOCOL_SCHEMA.md#structured-inference-and-tool-intent-additive-v1-frames-authenticated-315).

## CLI and Rust client

```sh
GG-CORE structured --model local-model --schema schema.json --prompt-file prompt.txt --max-tokens 256 --timeout-ms 120000
GG-CORE structured --model local-model --schema schema.json --stdin < prompt.txt
GG-CORE structured --model local-model --toolset tools.json --stdin < prompt.txt
```

The CLI reads schema, toolset and prompt files through no-follow opens, or bounded stdin read to EOF. It rejects repeated, unknown or conflicting arguments and out-of-range limits, and preserves prompt whitespace. It authenticates with `CORE_AUTH_TOKEN` on the same connection it uses for feature discovery and the request, and refuses a daemon that lacks the feature instead of falling back to raw inference. The whole exchange shares one timeout: the daemon deadline plus five seconds.

stdout receives only a completed, schema-valid document. Diagnostics go to stderr and never include daemon-provided text: a handshake refusal, a refused outcome or an error frame is reported by code only.

- `CliIpcClient::send_structured(request)` returns the JSON text and generated-token count after checking the response ID, the token and byte limits, and the schema.
- `CliIpcClient::send_tool_intent(request, &toolset)` compiles the request schema from the host's `ToolIntentContract`, requires both features, and returns `(ToolIntent, json, tokens)`. The `ToolIntent` is the validated typed value, `None` or `Proposed { tool, arguments }`.

The prompt is sent as raw text. Chat-template integration and the C and Python SDKs are not part of this slice.

## Data-only tool intent

A toolset manifest is a strict JSON object:

```json
{"schema_version":1,"tools":[{"name":"lookup","arguments":{"type":"object","properties":{"query":{"type":"string"}},"required":["query"],"additionalProperties":false}}]}
```

- 1 to 8 tools, each with exactly `name` and `arguments`. Names are 1 to 64 bytes of lowercase ASCII letters, digits, underscore and hyphen, and unique; `none` is reserved.
- `arguments` is a closed object schema under the contract above.

The compiler builds a root-only `oneOf` of closed objects, one per tool plus the no-tool branch `{"tool":"none"}`. Each branch has a singleton `tool` discriminator and that tool's exact argument schema. General and nested unions are refused. The union goes through the same compiler and limits as any wire schema, which has two consequences:

- **Depth budget.** The union root is depth 0, each branch object depth 1 and each `arguments` object depth 2, so an argument schema has 4 levels below its own root instead of 6. A deeper argument schema is refused with `UnsupportedSchema`.
- **Node budget.** The union root, the no-tool branch (2 nodes) and each tool's branch object and discriminator (2 nodes per tool) all count toward the 64-node limit. With 8 tools, the argument schemas share the remaining 45 nodes.
- **Size expansion.** The manifest is limited to 16 KiB, and the generated union is checked against the same 16 KiB wire limit. Each branch wrapper adds roughly 100 to 130 bytes, so a manifest close to the limit can expand past it, up to about 1 KiB for 8 tools. Such a manifest is refused with `SchemaTooLarge` rather than truncated.

A completed proposal is a suggestion only. It is not authorization, not an invocation, not evidence that any external operation succeeded, and not a trusted role. The runtime receives no tool handlers or credentials. Consumers must authorize the operation and validate current policy and arguments themselves. The host supplies model-appropriate prompt instructions; automatic tool prompting and multiple calls per response are out of scope.

## Outstanding

- Installed evidence on Ubuntu and macOS for the approved matrix in #160, and independent acceptance.
- The 64 MiB scratch allowance is supported by the Windows measurements above for small and mid-size grammars; it is still an accounting allowance, not a proven ceiling for every schema.
- Known quality limits: repetition penalty also applies to JSON punctuation, and field order is alphabetical.
- The structured CLI sends the prompt as raw text. Chat-template rendering is the host's responsibility on this path; there are no C or Python bindings for structured requests.
