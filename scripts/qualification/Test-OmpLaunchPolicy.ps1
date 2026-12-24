# Run on Windows from the source checkout. No GPU, model or signing required.
# #184 R3: the package launcher supplies OMP_WAIT_POLICY=PASSIVE to the daemon child only
# when the operator has not set it. Missing, empty, ACTIVE, PASSIVE and unknown operator
# values reach the child unchanged on both launch paths (direct, and ComSpec with -LogFile),
# the launcher never echoes a value, no child outlives the launcher, and an in-session
# launch leaves the caller's environment as it was. The stand-in CLI is a renamed signed
# powershell.exe whose `serve` command is a probe script found on PATH.
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$pkg = Join-Path $PSScriptRoot '..\..\packaging\qwen4-dev'
$saved = @{ USERPROFILE = $env:USERPROFILE; OMP_WAIT_POLICY = $env:OMP_WAIT_POLICY; PATH = $env:PATH }
New-Item -ItemType Directory -Path $root | Out-Null
try {
    $dst = Join-Path $root 'bin\models\qwen4'
    New-Item -ItemType Directory -Path $dst, (Join-Path $root 'profile'), (Join-Path $root 'probe') | Out-Null
    Copy-Item -LiteralPath (Join-Path $pkg 'scripts') -Destination $root -Recurse
    $standIn = Join-Path $root 'bin\gg-core-cli.exe'
    Copy-Item -LiteralPath (Join-Path $PSHOME 'powershell.exe') $standIn
    Set-Content (Join-Path $root 'probe\serve.ps1') -Encoding ascii -Value @'
$found = @([Environment]::GetEnvironmentVariables().GetEnumerator() | Where-Object { $_.Key -eq 'OMP_WAIT_POLICY' })
$line = if ($found.Count) { "present value=[$($found[0].Value)]" } else { 'absent' }
$line | Out-File -Encoding ascii $env:GG_OMP_PROBE
exit 9
'@
    $m = Get-Content (Join-Path $pkg 'qwen4.manifest.json') -Raw | ConvertFrom-Json
    $second = Join-Path $dst $m.shards[0].file
    $first = Join-Path $dst $m.shards[0].file.Replace('00002-of-', '00001-of-')
    [IO.File]::WriteAllText($first, 'abc'); [IO.File]::WriteAllText($second, 'def')
    $m.size_bytes = 3; $m.sha256 = (Get-FileHash $first).Hash
    $m.shards[0].size_bytes = 3; $m.shards[0].sha256 = (Get-FileHash $second).Hash
    $m | ConvertTo-Json -Depth 8 | Set-Content "$first.manifest.json" -Encoding UTF8
    $start = Join-Path $root 'scripts\Start-GgCore.ps1'
    $probeFile = Join-Path $root 'probe.txt'

    function Invoke-Launch([AllowNull()][string]$Value, [bool]$Present, [string]$Log) {
        Remove-Item -LiteralPath $probeFile -ErrorAction SilentlyContinue
        $psi = New-Object Diagnostics.ProcessStartInfo 'powershell.exe'
        $psi.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$start`""
        if ($Log) { $psi.Arguments += " -LogFile `"$Log`"" }
        $psi.UseShellExecute = $false; $psi.RedirectStandardOutput = $true
        $vars = $psi.EnvironmentVariables
        @($vars.Keys) | Where-Object { $_ -eq 'OMP_WAIT_POLICY' } | ForEach-Object { $vars.Remove($_) }
        if ($Present) { $vars['OMP_WAIT_POLICY'] = $Value }
        $vars['PSExecutionPolicyPreference'] = 'Bypass'
        $vars['PATH'] = (Join-Path $root 'probe') + ';' + $env:PATH
        $vars['GG_OMP_PROBE'] = $probeFile; $vars['USERPROFILE'] = Join-Path $root 'profile'
        $p = [Diagnostics.Process]::Start($psi)
        $out = $p.StandardOutput.ReadToEndAsync()
        if (-not $p.WaitForExit(120000)) { $p.Kill(); throw 'Launcher did not exit' }
        $left = @(Get-CimInstance Win32_Process | Where-Object { $_.ExecutablePath -eq $standIn })
        if ($left.Count) { throw "Daemon child outlived the launcher ($($left.Count))" }
        if (-not [IO.File]::Exists($probeFile)) { throw "Child never ran: $($out.Result)" }
        @{ child = (Get-Content $probeFile -Raw).Trim(); out = $out.Result }
    }

    $cases = @(
        @{ name = 'missing'; present = $false; value = $null; child = 'present value=[PASSIVE]'; origin = 'origin=launcher' },
        @{ name = 'empty'; present = $true; value = ''; child = 'present value=[]'; origin = 'origin=operator' },
        @{ name = 'ACTIVE'; present = $true; value = 'ACTIVE'; child = 'present value=[ACTIVE]'; origin = 'origin=operator' },
        @{ name = 'PASSIVE'; present = $true; value = 'PASSIVE'; child = 'present value=[PASSIVE]'; origin = 'origin=operator' },
        @{ name = 'unknown'; present = $true; value = 'probe-unknown-value'; child = 'present value=[probe-unknown-value]'; origin = 'origin=operator' }
    )
    foreach ($case in $cases) {
        foreach ($path in 'direct', 'comspec') {
            $log = if ($path -eq 'comspec') { Join-Path $root "log-$($case.name).txt" } else { '' }
            $r = Invoke-Launch $case.value $case.present $log
            $label = "$($case.name)/$path"
            if ($r.child -ne $case.child) { throw "$label child saw '$($r.child)', expected '$($case.child)'" }
            if ($r.out -notmatch [regex]::Escape($case.origin)) { throw "$label launcher did not report $($case.origin)" }
            if ($r.out -match 'probe-unknown-value') { throw "$label launcher echoed the operator value" }
            Write-Host "ok $label -> $($r.child)"
        }
    }

    # In-session launch: the caller's environment is unchanged afterwards.
    $env:USERPROFILE = Join-Path $root 'profile'
    $env:PSExecutionPolicyPreference = 'Bypass'
    $env:GG_OMP_PROBE = $probeFile
    $env:PATH = (Join-Path $root 'probe') + ';' + $env:PATH
    foreach ($value in @($null, 'ACTIVE')) {
        [Environment]::SetEnvironmentVariable('OMP_WAIT_POLICY', $value)
        & $start 6>$null | Out-Null
        $after = [Environment]::GetEnvironmentVariable('OMP_WAIT_POLICY')
        if ($after -ne $value) { throw "Caller OMP_WAIT_POLICY changed to '$after'" }
    }
    Write-Host 'PASS'
} finally {
    foreach ($key in $saved.Keys) { [Environment]::SetEnvironmentVariable($key, $saved[$key]) }
    Remove-Item Env:PSExecutionPolicyPreference, Env:GG_OMP_PROBE -ErrorAction SilentlyContinue
    Remove-Item -LiteralPath $root -Recurse -Force
}
