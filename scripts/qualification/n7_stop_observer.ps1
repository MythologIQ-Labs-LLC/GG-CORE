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
    try {
        $line = $p.StandardOutput.ReadLineAsync()
        if (-not $line.Wait(5000) -or $line.Result -ne 'ready') { throw 'Stop observer not ready' }
        # Registered before arming, so the external-load sample can exclude the observer.
        if ($script:loadSampler) { Add-HostLoadTarget 'observer' $p.Id }
        $p
    } catch {
        if (-not $p.HasExited) { $p.Kill() }
        $p.Dispose()
        throw
    }
}
# Give the observer a target 25 ms ahead, then wait for it on the same clock.
function Arm-StopObserver($p) {
    $target = [Diagnostics.Stopwatch]::GetTimestamp() + [long]([Diagnostics.Stopwatch]::Frequency / 40)
    $p.StandardInput.WriteLine([string]$target); $p.StandardInput.Flush()
    while ([Diagnostics.Stopwatch]::GetTimestamp() -lt $target) { }
}
function Complete-StopObserver($p, $sendStart, $sendEnd) {
    if ($null -eq $p) { return $null }
    $read = $p.StandardOutput.ReadToEndAsync()
    if (-not $p.WaitForExit(10000) -or -not $read.Wait(1000)) {
        if (-not $p.HasExited) { $p.Kill() }
        return @{ classification = 'INVALID'; valid = $false; reasons = @('observer timeout') }
    }
    try {
        $row = $read.Result | ConvertFrom-Json
        $row | Add-Member -NotePropertyName sendBeforeQpc -NotePropertyValue $sendStart
        $row | Add-Member -NotePropertyName sendAfterQpc -NotePropertyValue $sendEnd
        $target = $row.begin.targetQpc
        $limit = [Diagnostics.Stopwatch]::Frequency * 0.002
        if ($p.ExitCode -ne 0 -or $row.qpcFrequency -ne [Diagnostics.Stopwatch]::Frequency -or
            $sendStart -lt $target -or $sendEnd -lt $sendStart -or $sendEnd -gt $target + $limit) {
            $row.valid = $false
            $row.classification = 'INVALID'
            $row.reasons = @($row.reasons) + 'send alignment unavailable'
        }
        $row
    } catch { @{ classification = 'INVALID'; valid = $false; reasons = @('observer output unreadable') } }
}
