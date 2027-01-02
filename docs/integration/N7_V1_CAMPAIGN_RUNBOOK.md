# N7 / M2 v1 campaign prerequisites

**Isolated development proposal:** implements the already-recorded OD-14 and
OD-17 decisions from `docs/release/V1_MILESTONE_GATES.md`. It is not a release
or native allocation authorization. The Windows PowerShell launch path has
not been executed by this remote-only development lane.

## Before an authorized native campaign

- Separate review of the isolated source; approved integration and exact
  signed installed Windows x64 CPU build, pinned package manifest and
  approved Qwen2.5-0.5B fixture. No runtime dependency change in this patch.
- Confirm the **physical host** is quiet: no VM, build, download, game or
  competing work. The declaration is an operator assertion, not independently
  measured proof of these exclusions. The raw whole-OS counter is checked
  separately, with a conservative interpretation of other-process CPU:
  subtract **only the measured daemon**. Harness, observer, sampler and other
  daemons count as other load. A less conservative exclusion set would need
  explicit owner disposition; do not tune it after measurements.
- Launch both trace-off and trace-on from the same pinned install with
  `OMP_WAIT_POLICY=PASSIVE` inherited. Use fresh output directories. No
  automatic retry, reused binary after runtime change, or omitted failed run.

## Authorized execution pattern (not executed remotely)

From PowerShell in the approved source checkout, with operator-supplied
`$exe`, `$manifest`, `$manifestSha`, `$offDir`, `$onDir`, and model path:

```powershell
$env:OMP_WAIT_POLICY = 'PASSIVE'
& .\scripts\qualification\n7_packaged_stop_tail.ps1 -Daemons "newoff=$exe" -Out $offDir -ModelPath $model -ManifestSha256 $manifestSha -Reps 30 -V1Campaign -ConfirmIdlePhysicalHost -CollectHostLoad -CollectStopCpuObserver
& .\scripts\qualification\n7_packaged_stop_tail.ps1 -Daemons "newon=$exe" -TraceLabels newon -Out $onDir -ModelPath $model -ManifestSha256 $manifestSha -Reps 30 -V1Campaign -ConfirmIdlePhysicalHost -CollectHostLoad -CollectStopCpuObserver
python -I scripts/qualification/n7_campaign_gate.py --run $offDir --run $onDir --installed-manifest "newoff=$manifestSha=$manifest" --installed-manifest "newon=$manifestSha=$manifest"
```

The default contexts 8192/16384 and threads 0/1/2 are mandatory across
the full matrix. If an authorized campaign legitimately uses multiple
invocations, supply each distinct fresh run directory with `--run`; use
nonoverlapping `-RepOffset` ranges for each label/config. Each invocation
must have one predeclared warm-up, one label, a completed DONE marker and
its own raw results and traces. Do not combine stderr files by tag: native
queue IDs restart on every daemon launch. The new gate joins each invocation
separately and then evaluates the original matrix globally.

## What the gate does and does not claim

The harness declares its plan before launch, records inherited PASSIVE
at invocation and daemon level, retains exactly one initial warm-up cancel
as a distinct row, and verifies its functional result. A warm-up is excluded
from timing only, not from failure evidence. All measured rows, including
recovery, receive raw host samples; the actual stop observer is retained.
The gate checks unique invocation/cancel/daemon/request/repetition identities,
the signed-package manifest pins via the existing installed identity checker,
the warm-up receipt and traced release, aligned measured-cancel observers,
and nonoverlapping raw counter windows. Per label/context/thread/scenario
average other CPU is computed from total ticks, not an arithmetic mean of
rounded percentages, and must be strictly below 10%. Missing, invalid,
negative-residue or overlapping evidence cannot count; no dropping or
renumbering invalid rows. No pooling across cells. Every declared cell
requires 30 or more exact observations. The existing diagnostic tools and
historical mode remain available; never substitute those for this campaign.

`--preflight-only` checks the prerequisite receipt matrix without native
trace evaluation; even exit 0 is **not** a D2 PASS. The normal mode runs
existing R1-R8, D2 timing and trace-phase checks unchanged. A passing screen
does not attest operator claims, authenticate receipt provenance, verify
the actual signer on the reference machine, or constitute independent
acceptance or release GO. Preserve the full sealed evidence locally with
failure records. Native Run/Review and owner GO remain mandatory.

Model-free regression command:

```text
python -I -m unittest discover -s scripts/qualification -p "test_n7_campaign_gate.py"
```
