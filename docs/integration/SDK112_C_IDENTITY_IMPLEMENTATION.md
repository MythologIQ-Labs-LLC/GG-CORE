# #112 approved C identity and header namespace implementation

**Current disposition:** exact Windows C-only development qualification passed
at `50a4c97f`. See [consolidated native evidence](SDK112_C_IDENTITY_CONSOLIDATED.md).
The native header is retained on the separate successor; the old header is a
test-only fixture. The earlier implementation and qualification notes below
are historical, and do not imply a full platform or release verdict.

**Historical status: isolated source implementation, native qualification HOLD.** The
owner approved on 2026-12-28 the exact additive signature and the precise
3-retain/34-exclude macro disposition for isolated implementation/review.
This is not authorization to qualify, merge, release, publish SDK artifacts,
or amend v1.0.0. This successor is based on the exact reviewed proposal
`7b2719bcd10c6e71b1e4f0dcc899e666880bad6f`; the separately authorized C-only
qualification at `d906b89263e12b5f6f9b14799c434052bb6a070c` is unaffected.
Its results do not transfer to this successor.

## Implemented source contract

`CoreErrorCode core_get_build_identity_json(char **out_json);` is the sole
additive C signature. The shared library-owned version document retains the
CLI's compact JSON keys, ordering, plain version line, compile-time producer
identity, target and feature semantics. Encoding uses existing serde_json
rather than interpolating arbitrary strings. Two doc-hidden internal Rust
shims exist only to share the CLI/library implementation, not to promise
additional embedded Rust API stability. No dependency, Cargo feature, lockfile,
IPC protocol, runtime configuration or version change.

Call this query before creating a runtime/session if desired. No environment,
file, subprocess, model, IPC, or device query occurs at call time. The caller
must supply a writable correctly aligned char-pointer slot with no live
allocation needing release, or null. A null slot returns
`CoreErrorCode_NullPointer` and thread-local detail. A valid slot is reset to
null before serialization. Conversion/serialization failures leave it null
and return `CoreErrorCode_Internal` with thread-local detail. Success owns one
NUL-terminated UTF-8 allocation; release once with the same producer's existing
`core_free_string`. Success does not clear prior thread-local errors. Callers
must not attempt to free arbitrary pointers, use cross-library allocators, or
reuse freed allocations. This reports compiled features, not qualified runtime
capability.

An older library may lack the additive symbol. An application requiring it
must fail linking or explicitly detect its absence on the selected library,
never manufacture identity from a filename or the consuming application's
build information. Unknown source identity is not admissible for exact-source
SDK acceptance. An old binary using only the existing 31 imports must still
work against a qualified successor.

## C source compatibility migration notice

The following documented public C limits remain exact:
`MAX_BATCH_SIZE = 32`, `MAX_MODEL_ID_BYTES = 1024`, `MAX_TEXT_BYTES = 65536`.
The reviewed cbindgen configuration adds exactly 32 top-level exclusions;
the associated constants use the cbindgen 0.28.0
`/// cbindgen:ignore` marker because the top-level export exclusion pass
does not remove constants attached to structs by the Rust parser.
Rust values/visibility are unchanged. The approved namespace cleanup
intends to remove the following 34 names **from the generated C header**:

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

These leaked implementation names were present in the predecessor C header;
removing them is a source-compatibility change, even with the old binary ABI
preserved. Applications depending on any listed macro must replace that
dependency with their own deliberately named application constant or
documented producer contract as appropriate; do not assume an internal
runtime limit is frozen. There are no new replacement macro aliases or
compatibility include. This does not assert that every external consumer is
unaffected. The three retained macros can still collide intentionally.

## Evidence and mandatory hosted follow-up

At the source-only checkpoint, the historical generated header was kept byte-for-byte unchanged (source
blob `7882bf2841ffc014d575a144e3e7fb8408c6e330`, SHA-256
`51d2647c7aa8a40e51f066ad30d91ad4f2768267f3ec31267c0c223c1fec18eb`).
**The historical bytes are stale for this implementation and must not be packaged.**
They are now retained only at `scripts/qualification/fixtures/sdk112/gg_core_31.h`;
run `python scripts/qualification/sdk112_c_identity_gate.py header core-runtime/include/gg_core.h`
for the retained native header shape and syntax checks.
Cloud scratch has no Rust/cbindgen toolchain. The source controls deliberately
do not change the tracked header, do not claim native generation, and reject
the old header as a candidate successor. The exact expected delta is executable
in `scripts/qualification/sdk112_c_identity_gate.py`: the 31 existing
declaration strings, old type/enum/preprocessor source fingerprint after
subtracting only the new declaration, exactly one new declaration,
the three exact retained values, no other public value macros.
Its fixture mode derives a temporary expected header solely for source syntax
tests, never a deliverable or replacement for cbindgen.

Cloud model-free verification:
- 37/37 Python source and inventory controls passed (22 new). Controls refuse
  stale header, changed signature/layout/enum/limit, missing exclusion,
  reappearing or extra macro, duplicate/unreviewed declaration, wrong/unknown
  commit, wrong version, wrong feature set, duplicate JSON key, missing shared
  producer or missing output clearing.
- GCC/G++ strict C11/C++17 source-only syntax tested all 32 references and
  the new C consumer against the derived fixture. Both languages accepted
  ordinary identifiers using each removed name and still detected all three
  retained-name collisions. No Rust executable or native artifact was tested.
- Native Rust tests were authored for null refusal, independent allocations,
  shared exact JSON, retained last-error, injected conversion/serialization
  error null-slot invariants and concurrent thread-local state; the CLI test
  compares compact JSON bytes to the prior formatting contract. Not executed.

These commands are reproducible in isolated review environments only (not an
owner-workstation prerequisite):

```sh
python -m unittest discover -s scripts/qualification -p 'test_sdk112*py'
python scripts/qualification/sdk112_c_identity_gate.py source
python scripts/qualification/sdk112_c_identity_gate.py fixture scripts/qualification/fixtures/sdk112/gg_core_31.h
```

Once the canonical header has been regenerated, keep the separately pinned
historical blob under a distinct scratch path, verify its hash above, and
set `SDK112_HISTORICAL_HEADER` to that path for both regression test suites.
Pass that historical path to `fixture`; never derive the expected successor
from a newly generated header or relax the historical calibration to match it.

Before any native qualification or artifact staging, an explicitly authorized
fresh locked ffi build of this exact candidate must remove the old tracked
header in its **disposable checkout** and regenerate it via build.rs/cbindgen.
A successful Cargo command without a newly generated header is failure:
build.rs may warn rather than fail when generation fails. Furnish the real
generated bytes and sha256, preserve them in custody, then independently run:

```sh
python scripts/qualification/sdk112_c_identity_gate.py header path/to/regenerated/gg_core.h
```

This requires GCC/Clang-style C/C++ compiler tools for its syntax and collision
controls; it can run in an independent cloud review with the collected native
header. The gate validates expected shape, not generation provenance: actual
native-generation evidence is mandatory. Review and commit the actual
native-generated header only after a successful native run and independent
review; no manual edit, fixture copy, or post-processing.

Run the mandatory Rust/CLI tests and locked Windows x64 CPU/CUDA feature
matrix, including independent source-stamp absence/contradiction refusal.
Compile both old C lifecycle consumer (all old references, including all
31 imports) and new `scripts/qualification/sdk112_c_identity_consumer.c`
using the actual generated C header and matched extracted producer import
library. Confirm exact module path, header/import archive/export set and
old-client compatibility. Independently validate the real CLI `version --json`
document against the native build's exact source commit, version, target and
feature pins via `sdk112_c_identity_gate.py identity` (all pins are required);
provide that validated exact document as a file argument to the new C
consumer. Check loaded DLL identity byte-for-byte against it; deliberately
wrong CLI identity bytes must fail the consumer. Require native results on
owned string lifetime, null and error state, and audit package/rollback
receipts under the original #112 acceptance criteria. No evidence in this
source-only implementation qualifies a Windows build, DLL, CUDA model,
or release. **Keep #112 OPEN pending actual native evidence and review.**
