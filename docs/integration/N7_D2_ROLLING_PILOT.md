# D2 diagnostic pilot for #184

Keep the 30-repetition campaign on HOLD. Use fresh evidence directories.
No changes to the serving binary, R1–R8, or the owner thresholds are implied.

## Timing

Time from the consumer stop or deadline expiry through final work, admission
release and confirmed CPU quiet. ACK, terminal and the last positive CPU sample
are separate observations. Never subtract confirmation. The deadline screen
uses an upper bound from client start plus budget. Check the daemon deadline
anchor and clock correlation independently.

The rolling-v2 collector requests 10 ms sleeps and records actual monotonic
intervals in microseconds and process CPU deltas in 100 ns units. Units do
not imply timer accuracy. Windows process CPU accounting may advance in
coarse increments. Report the observed interval range, zero-delta fraction
and smallest positive CPU increment. Retain raw samples. Treat uncertain
accounting or missed samples as REVIEW.

At each sample end, walk back across whole deltas to cover at least 100001 us.
The extra microsecond covers timestamp truncation. Repeat from that boundary
for a second disjoint window. Each window must total strictly less than
150000 CPU ticks (15 ms). No shared intervals or interpolated work. A busy
sample advances out of the candidate pair without forcing a fresh 100 ms
poll. Record the second window end rounded up, including both windows.
The legacy tailWallMs display field now marks the last positive CPU sample
or observation start. Do not compare it to old coarse tail estimates.
Use confirmedQuietMs or deadlineToQuietUpperMs for D2. Keep old and new
samplers separate.

## Windows invocation

From the repository root, first run the following model-free commands.

```powershell
powershell.exe -NoProfile -File .\scripts\qualification\Test-N7D2.ps1
python -I -m unittest discover -s scripts/qualification -p "test_n7*.py"
```

For native runs use a fresh PowerShell process with **-Command** and actual
integer arrays. Passing 1,0 through -File can collapse the matrix. The
following example is for an authorized short diagnostic only. Set GG_EXE,
GG_MODEL, GG_PIN and GG_OUT in the calling PowerShell session to the installed
CLI, approved model, trusted package manifest SHA-256 and unused output prefix.

```powershell
powershell.exe -NoProfile -Command '& { & .\scripts\qualification\n7_packaged_stop_tail.ps1 -Daemons (''on='' + $env:GG_EXE) -TraceLabels on -Out ($env:GG_OUT + ''-on'') -ModelPath $env:GG_MODEL -ManifestSha256 $env:GG_PIN -Threads @(1,2,0) -Contexts @(8192,16384) -Reps 3 }'
powershell.exe -NoProfile -Command '& { & .\scripts\qualification\n7_packaged_stop_tail.ps1 -Daemons (''off='' + $env:GG_EXE) -Out ($env:GG_OUT + ''-off'') -ModelPath $env:GG_MODEL -ManifestSha256 $env:GG_PIN -Threads @(1,2,0) -Contexts @(8192,16384) -Reps 3 }'
```

The installed collector accepts one daemon per invocation. Both reports
require trace-on and trace-off labels. Preserve the original hashed runs.
In a fresh analysis directory copy the label-specific .err files and combine
the two results.jsonl files as UTF-8 JSON lines, retaining every row and both
identity records. Never mix different policies, binaries or runs to fill gaps.
Check all six tags per label before proceeding. Each label needs its own
manifest argument pointing to the identical trusted package.

```powershell
$common = @($analysis, '--labels','on,off','--trace-label','on','--off-label','off','--hash-labels','on,off','--threads','1,2,0','--contexts','8192,16384','--reps','3','--require-stream','--installed-manifest',"on=$pin=$manifest",'--installed-manifest',"off=$pin=$manifest")
python scripts/qualification/n7_stop_stage_report.py @common
python scripts/qualification/n7_d2_screen.py @common
```

Set $analysis, $pin and $manifest to the analysis directory, digest and
manifest file. The three-rep screen must stay incomplete. Inspect per-row
data and phase joins. Report the 8K auto-thread deadline separately.
No pass is transferable to other cells, binaries or installed acceptance.

## Advisory L2 review of c7576eb4

Disposition **revise before implementation**. Formal plan audit and independent
approval remain open. Do not implement or enable a runtime default on this basis.

1. The pilot inherited PASSIVE before process creation. An environment write
   inside main does not establish equivalent initialization order for native
   libraries. Demonstrate equivalence for the actual linked runtime on each
   platform, including Linux, or use an audited launcher setting before spawn.
   Require a documented safe initialization boundary. No process-global
   mutation in an embedder or after threads start.
2. In core-runtime/src/main.rs, only serve, the empty command and no command
   enter the daemon. Keep all other commands unchanged. Preserve startup,
   shutdown, sandbox order, Tokio settings and exit handling. Respect every
   existing operator value, including empty and non-Unicode values. Never log
   arbitrary values. Report the requested policy and its origin from the
   serving process. A separate version command cannot prove effective policy.
3. The 8K one-thread duration ratio 41361/39437 is about 1.049 and the 16K
   one-thread ratio 40722/31218 is about 1.304. Both exceed the proposed
   symmetric band. Keep both results and repeat paired trials with identical
   fixtures, order balancing and load records. Do not claim a speedup.
   Separate the policy comparison from R6 trace-on/off. Compare CPU over a
   common fixed window rather than the first poll of different samplers.
4. Require native proof that the unset candidate behaves like explicit PASSIVE
   and preserves explicit ACTIVE, plus clean idle/recovery and normal throughput.
   Check non-OpenMP builds. Roll back by reverting the default and rebuilding
   from the pinned baseline if any required control fails. No automatic retry,
   inherited acceptance, signing decision or release authorization.

## Replay notes

On the Windows pilot host the approved process-local invocation used
`powershell.exe -NoProfile -ExecutionPolicy Bypass -Command` for the reviewed
collector. Keep the array arguments inside the command block. Do not change
machine policy or Smart App Control. Keep traced and untraced labels distinct.

Replay the archived rows with the revised stage report. The activity endpoint
is the last positive CPU sample or the observation start if none was seen.
Only confirmedQuietMs represents both quiet windows. Missing confirmation
stays unknown. The origin residual compares the observation wall clock with
the initial wall clock plus stopwatch elapsed time. It cannot establish
daemon clock synchronization. Review negative confirmed offsets against raw
trace anchors. Never subtract the residual from D2 or R6.
