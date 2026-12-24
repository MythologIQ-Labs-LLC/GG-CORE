# Guest and host contention helpers, dot-sourced by n7_packaged_stop_tail.ps1 (moved
# unchanged from that file). Other-Cpu reads $script:d and Host-Load reads $HostLoadFile
# from the harness scope.
# Guest contention: CPU time of every process other than the measured daemon (the other staged
# daemons are idle while one is measured; a busy one is recorded, not hidden). A snapshot keys
# each process by PID + start time; the delta counts only processes in both snapshots plus the
# whole CPU of new ones. Subtracting two plain sums went negative (-1.1 in WS1 n7-ws1-dedbe5d)
# whenever a process exited mid-interval and took its accumulated CPU out of the second sum.
function Other-Cpu {
    $snap = @{}
    foreach ($p in Get-Process) { if ($p.Id -ne $script:d.Id) { try { $snap["$($p.Id)@$($p.StartTime.Ticks)"] = $p.TotalProcessorTime.TotalMilliseconds } catch { } } }
    $snap
}
function Other-CpuDelta($before, $after) {
    $sum = 0.0
    foreach ($k in $after.Keys) { $d = $after[$k] - $(if ($before.ContainsKey($k)) { $before[$k] } else { 0.0 }); if ($d -gt 0) { $sum += $d } }
    $sum
}
# Host contention is not observable from the guest; the operator may tail a host-side load
# log into the guest, and its last line travels with each throughput row for the report.
function Host-Load {
    if (-not $HostLoadFile -or -not (Test-Path -LiteralPath $HostLoadFile -PathType Leaf)) { return $null }
    $line = Get-Content -LiteralPath $HostLoadFile -Tail 1 -ErrorAction SilentlyContinue
    if ($line) { [string]$line } else { $null }
}
# Throughput with the contention observed around it: the daemon's own CPU share and every
# other guest process's share of the same wall interval, plus the host sample (moved
# unchanged from the harness loop; the caller adds tag and repetition).
function Measure-Throughput {
    $other0 = Other-Cpu; $cpuA = Cpu; $wall = [Diagnostics.Stopwatch]::StartNew()
    $tp = Infer $long 24
    $wallMs = [math]::Max(1, $wall.ElapsedMilliseconds); $cpuB = Cpu; $other1 = Other-Cpu
    $den = [double]($wallMs * $logicalCpus)
    $outHash = if ($tp.r.output) { ([BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes([string]$tp.r.output)))).Replace('-', '').Substring(0, 16) } else { $null }
    @{ kind = 'throughput'; ms = $tp.ms; tokens = $tp.r.tokens_generated; ok = (-not $tp.r.error); outputSha = $outHash; guestOtherCpuPct = [math]::Round(100.0 * (Other-CpuDelta $other0 $other1) / $den, 1); daemonCpuPct = [math]::Round(100.0 * ($cpuB - $cpuA) / $den, 1); logicalCpus = $logicalCpus; hostLoad = (Host-Load) }
}
