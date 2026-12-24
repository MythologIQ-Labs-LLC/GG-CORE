# Qwen4 development endurance check

Run from the matching checkout on Windows with Python 3.11+, PowerShell and one
idle NVIDIA GPU. Stop other GG-CORE sessions first. Use a trusted package, verify
its archive hash independently and run its Test-Package.ps1 before starting.
Install both model shards. Leave the receipt outside the package in a writable
directory. Each invocation needs a fresh receipt filename.

From the repository root in PowerShell, set $pkg to the unpacked package folder.

```powershell
$pkg = 'D:\gg-core-qwen4-dev'
python scripts/qualification/qwen4_endurance.py $pkg --receipt layout.json
python scripts/qualification/qwen4_endurance.py $pkg --receipt cycles.json --run
```

The first command checks the manifest against this checkout, both shard sizes,
and CLI and CUDA DLL presence. It records a CLI fingerprint. LAYOUT-ONLY does
not authenticate the executable, hash the weights or start any process.

The second command starts its own 8K daemon with an isolated IPC endpoint.
It generates five short replies per cycle and calls status and unload, then
reloads on the same daemon. The default is five cycles. For a longer test add
`--cycles 20 --requests 25`. Loading verifies the weights repeatedly, so expect
substantial disk traffic. The harness does not retry failed cycles.

The receipt reports working set and GPU usage in MiB. It prefers the Windows
process counters used by the functional journey and falls back to device totals.
A change of attribution between cycles stops comparison. Device drift after
clean process exit requires review when process attribution was available.
Compare loaded checkpoints with loaded and unloaded with unloaded. REVIEW
flags strictly rising samples after the first cycle or a sustained step up.
For five or six cycles, both final samples must exceed both first post-warmup
samples to flag a step. Longer runs compare three samples at each end.
Four cycles support only the strictly rising check. This is a diagnostic heuristic.
Allocator caching or desktop activity can contribute. REVIEW and FAIL return
nonzero. Inspect stage, cycles and error before rerunning. A PASS applies only
to the sampled workload. It cannot rule out transient peaks or prove leak freedom.
The existing 512 MiB reclamation allowance applies after unload and shutdown.

Each --run writes a separate RECEIPT.progress.jsonl file with a baseline marker
and one flushed record per completed cycle. Use fresh names for both files.
After interruption, retain complete lines as diagnostic evidence only. These
observations never certify a run or authorize resuming it. Only the final JSON
receipt contains a verdict. Inspect review_reasons, unload_evidence and both
private and working-set trends before attributing growth to a leak.
