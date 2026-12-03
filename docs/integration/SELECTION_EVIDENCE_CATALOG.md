# Selection evidence catalog (schema 1)

The offline catalog binds measurements to an exact artifact-set, runtime, environment and workload fingerprint plus backend, task and target. It is not a trust root. The independent approval process must inspect the receipt and supply the SHA-256 of the exact approved catalog bytes separately. Never derive the expected pin from an untrusted catalog at use time.

The root JSON object contains `schema_version: 1` and `records`. Each record contains `key` (four lowercase SHA-256 digests: artifact_set_sha256, runtime_sha256, environment_sha256, workload_sha256; plus backend, task, target), receipt_sha256, quality_bps, p95_inference_ms, p95_cold_load_ms (integer or null), resident_memory_bytes, working_memory_bytes, and streaming_supported. The catalog rejects unknown fields, duplicate applicability keys, invalid measurements, schema mismatches and more than 1024 records or 1 MiB. Exact lookup never falls back to a different environment or artifact.

From the core-runtime directory, the offline verification utility is:

```sh
cargo run --example verify_selection_evidence -- catalog.json EXPECTED_SHA256
```

Use the independently approved catalog digest, not a digest computed from the candidate immediately before verification. This verifies identity and structure, not measurement authenticity or real-model qualification.

Runtime integration remains separate: establish canonical identities for all serving assets and the exact backend-consumed bytes, runtime and environment; determine trusted workload applicability and live handle readiness; review shared-headroom disclosure before using evidence in selection traces. Do not turn the catalog into a client-supplied eligibility flag. No daemon ingestion, automatic model selection or loading authority is added in this increment.
