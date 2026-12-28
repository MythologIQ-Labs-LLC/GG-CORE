# #112 C producer identity and header namespace proposal

**Historical design proposal (preserved for decision traceability).** The owner
subsequently approved the exact ABI and 3-retain/34-exclude disposition for
isolated implementation/review. See [implementation custody and migration](SDK112_C_IDENTITY_IMPLEMENTATION.md). The proposal below describes the original HOLD, not the current implementation decision. This
proposal and source-only controls do not add functions, delete macros, change
the generated header, or authorize a qualification allocation. The isolated
C-only hosted run remains at its previously authorized SHA.

## Evidence and authority

- Exact examined source: `d906b89263e12b5f6f9b14799c434052bb6a070c`.
  Generated header blob `7882bf2841ffc014d575a144e3e7fb8408c6e330`,
  SHA-256 `51d2647c7aa8a40e51f066ad30d91ad4f2768267f3ec31267c0c223c1fec18eb`.
- [OD-9](https://github.com/MythologIQ-Labs-LLC/GG-CORE/blob/d906b89263e12b5f6f9b14799c434052bb6a070c/docs/release/V1_MILESTONE_GATES.md#owner-decisions)
  supports CLI, IPC, Rust, C and Python for existing functionality and authorizes
  the four #112 fix plans, each audited. It does not specify an identity ABI
  signature, ownership/error rules, or which existing header macro names may
  disappear. The [prior C SDK disposition](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112#issuecomment-8160552200)
  explicitly requires a separate reviewed identity/header plan. No such
  existing plan was found in the complete source tree at that SHA.
- `core-runtime/src/build_identity.rs` (blob
  `1171b46b20f9bca9ebf99d915e66dc1599cc2735`) already exposes producer
  VERSION, COMMIT and BUILD_DATE; build.rs canonicalizes a full Git commit,
  rejects a contradictory explicit stamp, and reports `unknown` when no
  producer source or stamp is available. `src/version_info.rs` (blob
  `7becf51209e9e971cac35ba32562e3ee486a7fa1`) composes the CLI JSON
  document including target, compiled features and CUDA architecture. The
  C header has no such producer identity query.
- `core-runtime/cbindgen.toml` already excludes internal constants because
  bare macros can collide with consumers. Today's exact header nevertheless
  exposes 37 value macros (not counting GG_CORE_H) and 31 public named
  function declarations. The extra macros are source-visible, not a
  declaration that every one is supported stable C API.

The exact tree contains two C consumer sources,
`core-runtime/examples/c/typed_consumer.c` and
`scripts/qualification/sdk112_c_consumer.c`; neither refers to any of the 37
names. No such name is referenced by non-comment, non-define header text.
Three names are referenced in public safety/bounds comments, and the typed
FFI enforces those limits. This is bounded source evidence, not proof that
external consumers do not use any macro.

## Proposed contract A: one additive C identity query

**Proposed signature (not implemented or authorized as a final ABI):**

```c
CoreErrorCode core_get_build_identity_json(char **out_json);
```

Use the existing error/status and owned-Rust-string conventions rather than
inventing a struct version/size negotiation protocol or returning raw static
pointers. This is a compiled producer query on the loaded DLL/library, not an
IPC status response, runtime instance, consumer executable, command launch,
file read, environment query, model/device probe, or source of qualified
capability claims. It may be called before creating any runtime or session.

Use a common library-owned, deterministic version-document implementation
shared by CLI version --json and this C entry point, built from the existing
producer provenance and compile-time feature set; do not duplicate the feature
list or trust the invoking consumer's GITHUB_SHA. Preserve the CLI plain
version output and CLI JSON keys, ordering and semantics; the existing CLI
document fields are name, version, commit, build_date, rust_version, features,
protocol_version, target and cuda_architectures. Keep the common implementation
out of the supported embedded Rust API promise unless separately reviewed;
a necessary internal CLI-to-library shim must be explicitly documented as
internal. Compiled features are not detected devices, loaded models or
qualification. Build identity does not replace package/DLL byte pins/signature
checks. Unknown commits may be reported truthfully but must fail exact-source
acceptance. Avoid adding dependencies or version/feature/lockfile changes.

Ownership and error proposal:

- Null out_json returns CoreErrorCode_NullPointer with thread-local detail.
  For non-null input the C caller must provide a writable, correctly aligned
  char-pointer slot without a live allocation requiring release; this API
  cannot validate arbitrary invalid pointers.
- Initialize the writable slot to null before potential fallible work.
  On success set it to one NUL-terminated UTF-8 owned string allocated by
  the same producer; caller releases it exactly once using the same loaded
  library's existing core_free_string. No borrowed allocation, process
  environment, session, mutable state or cross-library allocator mixing.
- Serialization/conversion failure yields CoreErrorCode_Internal, leaves
  the slot null, and sets thread-local error detail; no partial bytes and
  no intentional panic across the FFI boundary. Follow existing FFI error
  behavior on success (does not silently consume prior error state).
- Older binaries need not contain the additive symbol. An application
  requiring the new capability must discover absence safely (e.g. explicit
  GetProcAddress on the selected DLL) or fail a link/build rather than
  substituting a file/path-derived fabricated identity. An older client
  using only existing imports must still work on a successor. Never
  alter existing 31 declaration signatures, enum values, layouts,
  allocator protocol or ownership.

Mandatory subsequent gates (not executed here): regenerate the header in
a fresh locked ffi build, exact generated-header source diff, CLI unchanged
version fixtures, producer identity unit tests, absent/contradictory source
stamp checks, null output refusal and owned-string lifecycle/no partial output,
JSON exact key/value feature parity with the CLI for the same producer, repeated
and concurrent calls, old 31 imports and exact retained ABI layouts. Verify a
new external C consumer sees the selected DLL's compiled identity (compare to
independent expected build and loaded module path), wrong-version/unknown
refusal, matched import archive/export set, old-client compatibility and
package/rollback receipts. Native Windows x64 CPU and CUDA under approved
feature matrix and each mandatory owner/reviewer acceptance gate remain in
force. Never transfer results from the model-free C-only qualification or
the previous Python wheel to this future implementation.

## Proposed contract B: narrowly classified C macro cleanup

Recommended disposition for review: retain, document and test the following
three existing C limits at their current names and values (no runtime changes):

| Name | Value | Why retain |
| --- | ---: | --- |
| MAX_BATCH_SIZE | 32 | Public typed batch safety/size comment |
| MAX_MODEL_ID_BYTES | 1024 | Deliberate typed FFI re-export and public safety comment |
| MAX_TEXT_BYTES | 65536 | Public bounded text safety comment |

Recommend excluding the other 34 current value macros from generated public
header, **only after review of this explicit roster, consumer impact and
owner disposition**:

```text
CAPABILITY_SCHEMA_VERSION
DEFAULT_MAX_HISTORY
DEFAULT_PER_CALL_FALLBACK
DEFAULT_SWITCH_WAIT_MS
ENVIRONMENT_SCHEMA_VERSION
EXIT_HEALTHY
EXIT_UNHEALTHY
HARDWARE_PROFILE_SCHEMA_VERSION
InferenceParams_MAX_TIMEOUT_MS
MAX_ARTIFACT_MANIFEST_BYTES
MAX_ARTIFACT_MANIFEST_PATH_BYTES
MAX_CATALOG_BYTES
MAX_FIELD_LENGTH
MAX_INPUT_TOKENS
MAX_OUTPUT_BYTES
MAX_POLICY_BYTES
MAX_RELEASE_WAIT_MS
MAX_SCHEMA_BYTES
MAX_STATUS_WAIT_MS
MAX_STRUCTURED_OUTPUT_TOKENS
MAX_STRUCTURED_TIMEOUT_MS
MAX_STRUCTURED_TOKENS
MAX_SWITCH_WAIT_MS
MAX_TRACE_ALLOWED_IDS
MAX_TRACE_MODEL_ID_BYTES
MAX_WORKLOAD_BYTES
MIN_DEFAULT_TOTAL_MEMORY
MIN_EXPLICIT_MEMORY
ModelEncryption_PBKDF2_ITERATIONS
N_UBATCH
PAGE_TOKENS
QUANT_BLOCK_SIZE
SELECTION_TRACE_SCHEMA_VERSION
SWITCH_OPERATION_ID_HEX_LEN
```

These are source-visible internal implementation, IPC/CLI schema/limits,
resource or engine tuning names, not referenced in generated C declarations.
Do not alter their actual Rust values or behavior. Do not remove a macro
merely because it collides: removal is a C *source compatibility change*,
even when binary ABI is unchanged. The entire removed roster must be in
the migration notice and owner-reviewed pre-v1 disposition; a consumer
compiling against a previous header may depend on a name we cannot see.
If the owner requires a temporary opt-in compatibility header or prefixed
replacements, review that additional public source contract separately;
do not keep every macro in the new default include merely to count a pass.

After approval, implement explicit cbindgen export exclusions (not a manual
header edit or postprocessing of the generated header). Associated constants
(e.g. InferenceParams_MAX_TIMEOUT_MS and ModelEncryption_PBKDF2_ITERATIONS)
may require exclusion by their actual cbindgen source identifiers rather than
spelling from the rendered header; confirm exact native regeneration and
fail closed if they remain. Retain all 31 original
declarations plus the separately approved additive identity declaration; leave
all existing struct/enum layouts and values untouched. Fresh locked native
header generation must fail qualification if missing, not match reviewed
baseline with the explicit expected deltas, or expose any unexpected macros.
Retain C11/C++ syntax checks, compare exact public function signatures, and
test that a downstream ordinary identifier using each removed name compiles
with the regenerated header. Three retained documented limits still collide by
design; they are proposed compatibility exceptions, not a zero-collision
promise. No C source or generated-header mutation was made in this proposal.

## Current executable source evidence

Files: `scripts/qualification/sdk112_header_inventory.py` and
`sdk112_header_baseline.json` are a pinned source snapshot showing all 31
declarations and 37 macros and a nonmacro source fingerprint. Inspecting the
same header detects added/removed/changed declarations/macros and detects
changes to the nonmacro body (types/enums/other text). The baseline is not
regenerated automatically; any intended difference remains REVIEW_REQUIRED
until an explicit review updates the snapshot. A raw hash is reported
separately from a conservative source comparison; no output asserts ABI
qualification. It is a bounded generated-header inventory, not a C parser,
cbindgen replacement, independent tamper-proof evidence or supported API list.

In isolated Linux cloud scratch, not the owner's workstation or a hosted
Actions allocation, 15/15 source controls PASS, including macro
add/remove/value drift, declaration add/remove/signature drift, struct and
enum drift, duplicate/name guards, and no inferred ABI promotion. Five
single-mutation guard controls were detected (ignore macro changes, ignore
nonmacro structure, permit duplicate defines, drop header guard check,
promote ABI). The exact header blob was independently read back. GCC/G++ 14.2
strict syntax-only C11 and C++17 compiled references to all 31 declarations.
For each of the 37 macro names a C enum using that identifier compiled in
isolation, then failed compilation when the generated header was included.
This is an actual source namespace collision demonstration, *not* proof of
an observed downstream bug, a Windows DLL link or native runtime behavior.

Reproducible model-free source commands (future isolated review environments):

```sh
python scripts/qualification/sdk112_header_inventory.py
python -m unittest discover -s scripts/qualification -p test_sdk112_header_inventory.py
python scripts/qualification/sdk112_header_compile_probe.py --cc gcc --cxx g++
```

The optional syntax probe requires GCC/Clang-style C and C++ compilers;
absence is a failure of the probe, not a successful skip. No Rust build,
cbindgen regeneration, native Windows packaging/link/ABI or model test was
attempted here; no existing acceptance gate was changed.

**Owner/reviewer decision needed:** confirm the single proposed additive
identity ABI, shared producer document and allocator/error semantics; confirm
the 3-retain/34-exclude or another explicit macro disposition with migration
contract. Until this review, keep #112 OPEN and hold the implementation and
new qualification. This prepared plan, exact source inspection and test
controls are not a self-approval of the plan or formal independent assurance.
