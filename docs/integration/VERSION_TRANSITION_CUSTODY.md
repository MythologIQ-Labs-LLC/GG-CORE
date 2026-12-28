# #112 Windows distinct-version transition custody

**Scope:** model-free, offline replay of a copied Windows x64 development or release
package lifecycle evidence bundle for the already-authorized M5.3/M6.6/M7.3
upgrade/rollback prerequisite. A consistent bundle is not a qualified release.

The earlier isolated development run recorded a real distinct-version upgrade,
corrupt rollback refusal, rollback, rollforward and three preserved sentinels
([#112 evidence](https://github.com/MythologIQ-Labs-LLC/GG-CORE/issues/112#issuecomment-7492248859)).
Its summary receipt did not retain independently replayable per-phase pointer,
launcher and installed-file observations. Preserve that historical result.
Do not fabricate, reconstruct or relabel missing snapshots from its booleans.

The new tool checks the copied bytes, not a declared `PASS` flag. It does not
invoke an installer, launcher, rollback command or external consumer, change an
installation, sign artifacts, require a user workstation, or start hosted CI.

## Capture contract for a later independently authorized run

Use fresh disposable install/data locations and distinct immutable package
versions and source commits. Do not use production prefixes or application data.
Preserve these six phases in order; capture immediately after each corresponding
operation, before the next. Record a caught **failed verification** diagnostic
from the corrupt rollback attempt before restoring the header, not a generic
exception. The pinned rollback implementation names the old target, header digest
mismatch and unchanged successor explicitly.

| Phase directory | Observed operation | Current | Previous | Version directories |
|---|---|---|---|---|
| `predecessor_installed` | install old; create synthetic sentinels | old | absent | old |
| `successor_installed` | install new | new | old | old/new |
| `corrupt_target_refused` | explicitly request rollback to old after changing old `gg_core.h`; verify refusal | new | old | old/new; only old header differs |
| `target_restored` | restore original header bytes; verify package | new | old | old/new |
| `rolled_back` | default rollback to previous | old | new | old/new |
| `rolled_forward` | explicitly rollback to new | new | old | old/new |

Within each phase copy these observations from the disposable prefix and data
directory. Capture complete version directory file inventories, including their
`gg-core-package.json` and `SHA256SUMS` files. Take copies rather than mutable
hardlinks or links to a live tree; exclude unrelated logs and actual user data.
Do not silently omit a pointer if it exists. Collect the raw launcher result
from `bin/gg-core-cli.cmd version --json` and the actual command observation.

```text
bundle/
  predecessor_installed/
    install/
      current.txt
      bin/gg-core-cli.cmd
      <old-version>/... full installed version directory ...
    data/
      models/qualification-sentinel
      tokenizers/qualification-sentinel
      state/qualification-sentinel
    launcher.json
    command.json
  successor_installed/
    ... same scope, with previous.txt and both version directories ...
  corrupt_target_refused/
  target_restored/
  rolled_back/
  rolled_forward/
```

Each phase's `command.json` has exactly:

```json
{
  "action": "rollback",
  "target": "<old-version>",
  "result": "REFUSED",
  "launcher_exit_code": 0,
  "diagnostic": "<actual caught failed verification diagnostic>"
}
```

For successful operations use `result: "COMPLETED"`, an empty diagnostic
and action `install`, `restore` or `rollback` as shown in the table. The
target is the intended version (old for restoration and rollback; new for
rollforward). Preserve the actual launcher exit code. This is a command
observation, not independently authenticated process telemetry. Preserve
transcripts separately for an independent reviewer; do not place them in
the strictly scoped bundle. A refusal record must be corroborated by the
corrupted package snapshot, unchanged pointers and working successor launcher.

Record plan JSON **before** the transition using separately established package
manifest/CLI byte digests, expected launcher script digest and synthetic sentinel
digests. Version strings and source commits are distinct; `target` is
`windows-x86_64`. Features, label and Authenticode metadata must match their
exact package manifest. The two role objects have the same fields:

```json
{
  "schema": "gg-core-version-transition-custody/v1",
  "old": {
    "version": "<old-version>",
    "commit": "<40 lowercase hex>",
    "target": "windows-x86_64",
    "features": ["<actual compiled feature>"],
    "label": "dev",
    "authenticode": "not-checked",
    "manifest_sha256": "<64 lowercase hex>",
    "cli_sha256": "<64 lowercase hex>"
  },
  "new": {
    "version": "<new-version>",
    "commit": "<40 lowercase hex>",
    "target": "windows-x86_64",
    "features": ["<actual compiled feature>"],
    "label": "dev",
    "authenticode": "not-checked",
    "manifest_sha256": "<64 lowercase hex>",
    "cli_sha256": "<64 lowercase hex>"
  },
  "launcher_sha256": "<64 lowercase hex>",
  "sentinels": {
    "models/qualification-sentinel": "<64 lowercase hex>",
    "tokenizers/qualification-sentinel": "<64 lowercase hex>",
    "state/qualification-sentinel": "<64 lowercase hex>"
  }
}
```

Pin the exact SHA-256 of plan JSON outside the bundle. Once immutable copied
evidence is staged, generate the canonical digest (sorted relative file paths
mapped to SHA-256 and byte length; empty directories are not evidence):

```sh
python3 scripts/qualification/version_transition_custody.py index --bundle /safe/copied/bundle
```

Retain that digest with independent capture provenance, plan digest and
transcripts; do not derive expected pins from untrusted substituted evidence
on the reviewer side. Transfer the bundle and plan through authorized custody.
An independent reviewer can then execute on an available isolated Python 3.8+
host, without Windows or model weights:

```sh
python3 scripts/qualification/version_transition_custody.py verify \
  --bundle /safe/copied/bundle --plan /safe/copied/plan.json \
  --plan-sha256 <independently-pinned-plan-digest> \
  --bundle-sha256 <independently-pinned-bundle-digest>
```

This check verifies exact raw file bytes against both independent pins, the
versioned package manifests, checksums and full scoped inventories; strictly
ordered phase identity, pointer contents, launcher identity and executable
digest; header-only corruption, refusal with unchanged state, exact restoration,
and named sentinel preservation. It rejects duplicate JSON keys, unsafe and
case-colliding paths, symlinks/reparse points, missing/unexpected captured files,
and evidence drift during replay.

Success exits zero **only for internally consistent copied custody** and
produces `status:HOLD`, `custody_consistent:true`,
`evidence_attested:false`, `release_authorized:false` and
`application_state_migration:NOT_RUN`. Invalid/incomplete evidence exits 1
with HOLD. The verifier cannot prove that commands actually ran, that the
reported process was the pinned executable, that current or previous pointers
were captured faithfully, that the archives were transported intact, or that
a signature is valid. Those remain independently witnessed acceptance checks,
as do genuine application-state migration, external-consumer compatibility,
and M5.3/M6.6/M7.3 gate authority. This does not change any ABI or native
runtime behavior; no milestone or issue is closed by a replay.

## Synthetic regression suite

```sh
python3 -m unittest discover -s scripts/qualification -p test_version_transition_custody.py -v
```

Fixtures use inert byte strings, deliberately not actual binaries or a real
installer. The complete synthetic bundle should return HOLD with custody
consistency; negative fixtures demonstrate rejection of stale identities,
same-version substitution, tampered package bytes, missing restoration,
pointer drift, non-discriminating refusal, sentinel drift and malformed custody.
