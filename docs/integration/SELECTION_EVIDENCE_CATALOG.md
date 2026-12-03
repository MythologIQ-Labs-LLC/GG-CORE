# Selection evidence catalog (schema 1)

The offline catalog binds measurements to an exact artifact-set, runtime, environment and workload fingerprint plus backend, task and target. It is not a trust root. The independent approval process must inspect the receipt and supply the SHA-256 of the exact approved catalog bytes separately. Never derive the expected pin from an untrusted catalog at use time.

The root JSON object contains `schema_version: 1` and `records`. Each record contains `key` (four lowercase SHA-256 digests: artifact_set_sha256, runtime_sha256, environment_sha256, workload_sha256; plus backend, task, target), receipt_sha256, quality_bps, p95_inference_ms, p95_cold_load_ms (integer or null), resident_memory_bytes, working_memory_bytes, and streaming_supported. The catalog rejects unknown fields, duplicate applicability keys, invalid measurements, schema mismatches and more than 1024 records or 1 MiB. Exact lookup never falls back to a different environment or artifact.

From the core-runtime directory, the offline verification utility is:

```sh
cargo run --example verify_selection_evidence -- catalog.json EXPECTED_SHA256
```

Use the independently approved catalog digest, not a digest computed from the candidate immediately before verification. This verifies identity and structure, not measurement authenticity or real-model qualification.

Runtime integration remains separate: establish canonical identities for all serving assets and the exact backend-consumed bytes, runtime and environment; determine trusted workload applicability and live handle readiness; review shared-headroom disclosure before using evidence in selection traces. Do not turn the catalog into a client-supplied eligibility flag. No daemon ingestion, automatic model selection or loading authority is added in this increment.

## Artifact-set identity

The companion inventory verifier accepts a separately pinned schema-1 JSON manifest containing `schema_version` and `assets`. Each asset has `role`, `path`, `size_bytes`, and lowercase `sha256`. Roles are weights, manifest, tokenizer, labels, chat_template, external_tensor, and other_serving_asset. Paths are relative to the operator's staging root, begin with models/ or tokenizers/, and use portable ASCII path components. At least one weights entry is required. The verifier rejects duplicate case-insensitive paths, zero-length assets, invalid digests, traversal and oversized inventories (256 entries, 1 MiB). Each listed file is opened through existing regular-file custody and read within its approved size plus one byte, then compared with the approved length and digest.

```sh
cargo run --example verify_artifact_set -- STAGING_ROOT assets.json EXPECTED_SHA256
```

Use the verified exact manifest SHA-256 as `artifact_set_sha256` in evidence keys. Preserve the exact approved manifest bytes; whitespace or ordering changes require a new pin. The operator is responsible for inventory completeness, including external tensor files, tokenizer, labels and templates where applicable, and must protect the staging tree against concurrent writers and directory replacement. This is offline verification of listed bytes, not native-consumption attestation, runtime readiness, or permission to execute. An omitted dependency, a later file substitution, a parent-directory race or in-place rewrite during native loading is outside this receipt. No automatic catalog admission or loading was added.

## Collecting partial runtime and hardware observations

```sh
cargo run --example inspect_selection_environment -- PATH_TO_PACKAGED_GG_CORE
```

The utility emits process-visible CPU architecture, target OS, parallelism, selected usable SIMD features, and the x86-64 CPUID vendor/signature where available, plus SHA-256 of the nominated runtime executable. Its hardware observation digest covers the exact versioned compact JSON observation. It is not a machine serial, and no identifying host name or user information is collected. Virtualized and heterogeneous hardware can expose incomplete or differing CPU facts. Use the output as one input to the reviewed evidence manifests, never directly as environment_sha256 or runtime_sha256: the nominated executable is not proven to be running, native libraries, OS build, driver versions, accelerators and daemon configuration are not included. Both completeness flags are intentionally false. The utility has no daemon connection or selection authority.
