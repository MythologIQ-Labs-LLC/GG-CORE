# #171 authentication-negative evidence completeness

Baseline eec455a5ef814e8d3bc459e2d79260ae4eec352d; L2/L3 isolated evidence-harness change. No production authorization or policy changes.

The typed CLI prints successful result JSON on stdout and failures on stderr. The old negative helper could accept an authentication-error exit with typed stdout, or a malformed/duplicate-key model listing. The dedicated CI workflow also omitted the readiness-negative test module and did not trigger on the negative helper.

Scoped preimplementation review: use existing strict JSON hooks; refuse malformed model entries/capability arrays, duplicate keys and any typed stdout on failure. Empty capability arrays and truly empty authenticated-denial stdout remain accepted. No model or prompt text is recorded, no dependencies or runtime changes. Add synthetic regression controls and run all typed ONNX test modules in the dedicated workflow; preserve prior native evidence and do not claim latest native acceptance. Exact-head CI and independent review required before merge. No P0/switch/GPU branch mutation.
