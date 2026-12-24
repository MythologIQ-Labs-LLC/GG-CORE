# #184 external host-load sampling (DIAGNOSTIC input), dot-sourced by
# n7_packaged_stop_tail.ps1 for -CollectHostLoad. host_load_sampler.py runs as its own
# process and is idle while a row is measured; the harness asks it for one snapshot before
# and one after each row and records the raw counters. No percentage, limit or definition of
# "external" is applied here.
$script:loadSampler = $null

function Start-HostLoadSampler {
    $psi = New-Object Diagnostics.ProcessStartInfo 'python.exe'
    $psi.Arguments = "-I `"$(Join-Path $PSScriptRoot 'host_load_sampler.py')`""
    $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true
    $psi.RedirectStandardInput = $true; $psi.RedirectStandardOutput = $true
    $p = [Diagnostics.Process]::Start($psi)
    $line = $p.StandardOutput.ReadLineAsync()
    if (-not $line.Wait(5000) -or $line.Result -ne 'ready') {
        if (-not $p.HasExited) { $p.Kill() }
        throw 'Host-load sampler not ready'
    }
    $script:loadSampler = $p
    $added = Send-HostLoadCommand "add harness $PID"
    if ($null -eq $added -or $added.added -ne 'harness') { throw 'Host-load sampler refused the harness' }
}

# One command, one JSON reply. A sampler that does not answer is stopped, and every later
# sample is then recorded as unavailable instead of blocking the run. The line is written as
# ASCII bytes: Windows PowerShell 5.1 prefixes a byte-order mark under a UTF-8 console.
function Send-HostLoadCommand([string]$text) {
    $p = $script:loadSampler
    if ($null -eq $p -or $p.HasExited) { return $null }
    try {
        $bytes = [Text.Encoding]::ASCII.GetBytes($text + "`n")
        $p.StandardInput.BaseStream.Write($bytes, 0, $bytes.Length)
        $p.StandardInput.BaseStream.Flush()
        $line = $p.StandardOutput.ReadLineAsync()
        if (-not $line.Wait(2000)) { throw 'no reply' }
        $line.Result | ConvertFrom-Json
    } catch {
        Stop-HostLoadSampler
        $null
    }
}

function Add-HostLoadTarget([string]$role, [int]$id) {
    if ($null -eq $script:loadSampler) { return }
    $null = Send-HostLoadCommand "add $role $id"
}

function Read-HostLoadSnapshot {
    if ($null -eq $script:loadSampler) { return $null }
    Send-HostLoadCommand 'snap'
}

# The field added to a row. Empty when sampling was not requested, so earlier receipts keep
# their shape. "valid" states only that both raw snapshots were taken.
function Get-HostLoadSample([bool]$requested, $begin, $end) {
    if (-not $requested) { return @{} }
    $ok = $null -ne $begin -and $null -ne $end -and $null -ne $begin.system -and $null -ne $end.system
    @{ hostLoadSample = @{ sampler = 'system-times-v1'; valid = $ok; begin = $begin; end = $end } }
}

function Stop-HostLoadSampler {
    $p = $script:loadSampler
    $script:loadSampler = $null
    if ($null -eq $p) { return }
    try { if (-not $p.HasExited) { $p.Kill(); $null = $p.WaitForExit(2000) } } catch { }
    $p.Dispose()
}
