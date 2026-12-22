# #184 R3 separately timed stop CPU observer (DIAGNOSTIC). Dot-sourced by
# n7_packaged_stop_tail.ps1 for -CollectStopCpuObserver. stop_cpu_observer.py runs as its
# own process, armed before the cancel; the harness sends the cancel at the target tick of
# the shared QueryPerformanceCounter clock. Independent of rolling-v2, confirmedQuietMs and
# the e0ff3f26 upper bound (stopCpu300), which it never changes.
function Start-StopObserver {
    $psi = New-Object Diagnostics.ProcessStartInfo 'python.exe'
    $psi.Arguments = "-I `"$(Join-Path $PSScriptRoot 'stop_cpu_observer.py')`" $($script:d.Id)"
    $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true
    $p = [Diagnostics.Process]::Start($psi)
    $ready = $p.StandardOutput.ReadLine()
    if ($ready -ne 'ready') { $p.WaitForExit(5000) | Out-Null; throw "Stop observer not ready: $ready" }
    $p
}
# Give the observer a target 25 ms ahead, then wait for it on the same clock.
function Arm-StopObserver($p) {
    $target = [Diagnostics.Stopwatch]::GetTimestamp() + [long]([Diagnostics.Stopwatch]::Frequency / 40)
    $p.StandardInput.WriteLine([string]$target); $p.StandardInput.Flush()
    while ([Diagnostics.Stopwatch]::GetTimestamp() -lt $target) { }
}
function Complete-StopObserver($p) {
    if ($null -eq $p) { return $null }
    $text = $p.StandardOutput.ReadToEnd()
    if (-not $p.WaitForExit(10000)) { $p.Kill(); return @{ classification = 'INVALID'; valid = $false; reasons = @('observer timeout') } }
    try { $text | ConvertFrom-Json } catch { @{ classification = 'INVALID'; valid = $false; reasons = @('observer output unreadable') } }
}
