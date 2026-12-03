# Structured inference: first implementation slice (#315)

This is an offline schema compiler and complete-output validator, not a serving feature yet. The supported restricted JSON Schema contract has a closed object root: every object has properties, required (all declared fields exactly once), and additionalProperties:false. Nested arrays with items, objects, string, boolean, null and integer are supported. String enums and property names are restricted to nonempty ASCII letters/digits/underscore/hyphen (64 bytes). Integers are plain JSON integer values up to 18 decimal digits in magnitude; floating-point encodings are rejected. Other keywords, optional fields, unions, general numbers and references are refused, not ignored. Limits: 16 KiB schema, 64 KiB output, schema depth 6, 64 schema nodes, 16 properties or enum members per node, strict JSON depth 16 and 256 entries per container. These are initial contract limits, not arbitrary input grammar support.

The compiler emits deterministic GBNF with canonical object field order; independent complete-output validation accepts any object field order. Grammar alone does not enforce every parser/resource limit or valid surrogate pairing. Treat invalid final output as failure, never success. The validator rejects duplicate keys at every level (including escaped aliases), trailing documents, unknown fields and mismatched values. It does not perform egress sanitization, prove native generation completed, or authorize tools. Raw model output must not be released as validated data.

```sh
cargo run --example inspect_structured_contract -- schema.json
cargo run --example inspect_structured_contract -- schema.json output.json
```

Next: connect the generated grammar to the locked llama-cpp-2 sampler, ensure grammar state observes generated tokens only (not prompt tokens), keep the native prepared-context/stop/admission path, validate complete sanitized output and decoded string contents, reject truncation/refusal and negotiate a separate authenticated IPC capability. No native grammar parsing, sampling, real-model output, tool intent serving or IPC qualification is claimed by this slice.
