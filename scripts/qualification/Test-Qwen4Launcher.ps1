# Run on Windows from the source checkout. No GPU, model or signing required.
# Checks the package launcher: a failed start releases the launcher mutex and restores
# the caller's environment, and a second launcher is refused while one holds the mutex.
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$pkg = Join-Path $PSScriptRoot '..\..\packaging\qwen4-dev'
$savedProfile = $env:USERPROFILE
$savedToken = $env:CORE_AUTH_TOKEN
New-Item -ItemType Directory -Path $root | Out-Null
$probe = Join-Path $root 'probe.ps1'
$guard = $null; $held = $false
try {
    $dst = Join-Path $root 'bin\models\qwen4'
    New-Item -ItemType Directory -Path $dst, (Join-Path $root 'profile') | Out-Null
    Copy-Item -LiteralPath (Join-Path $pkg 'scripts') -Destination $root -Recurse
    # A stand-in CLI that exits non-zero on the serve arguments.
    Copy-Item -LiteralPath (Join-Path $env:SystemRoot 'System32\where.exe') (Join-Path $root 'bin\gg-core-cli.exe')
    $m = Get-Content (Join-Path $pkg 'qwen4.manifest.json') -Raw | ConvertFrom-Json
    $second = Join-Path $dst $m.shards[0].file
    $first = Join-Path $dst $m.shards[0].file.Replace('00002-of-', '00001-of-')
    [IO.File]::WriteAllText($first, 'abc'); [IO.File]::WriteAllText($second, 'def')
    $m.size_bytes = 3; $m.sha256 = (Get-FileHash $first).Hash
    $m.shards[0].size_bytes = 3; $m.shards[0].sha256 = (Get-FileHash $second).Hash
    $m | ConvertTo-Json -Depth 8 | Set-Content "$first.manifest.json" -Encoding UTF8
    $env:USERPROFILE = Join-Path $root 'profile'
    $env:CORE_AUTH_TOKEN = 'caller-value'
    $start = Join-Path $root 'scripts\Start-GgCore.ps1'

    $firstLog = Join-Path $root 'log dir\daemon.log'
    New-Item -ItemType Directory (Split-Path $firstLog) | Out-Null
    & $start -LogFile $firstLog 3>$null
    if ($LASTEXITCODE -eq 0) { throw 'Failed daemon start reported success' }
    # The daemon's output is redirected to a log path that contains a space. (The renamed
    # where.exe stand-in prints nothing without its MUI file, so only creation is checked.)
    if (-not [IO.File]::Exists($firstLog)) { throw 'Daemon log not created' }
    if ($env:CORE_AUTH_TOKEN -ne 'caller-value' -or $env:GG_CORE_N_CTX) { throw 'Environment not restored' }
    # Another process can take the mutex only if this thread released it.
    Set-Content $probe -Encoding ascii -Value @'
$m = [Threading.Mutex]::new($false, 'Local\GG-Core-Qwen4-Dev-Serve')
try { $ok = $m.WaitOne(0) } catch [Threading.AbandonedMutexException] { $ok = $false }
if ($ok) { $m.ReleaseMutex() }; $m.Dispose(); if ($ok) { exit 0 } else { exit 3 }
'@
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File $probe
    if ($LASTEXITCODE -ne 0) { throw 'Launcher mutex still held after a failed start' }

    # A launcher that died without releasing the mutex (window closed, process killed)
    # must not block the next start: the abandoned mutex is taken over.
    Set-Content $probe -Encoding ascii -Value @'
$m = [Threading.Mutex]::new($false, 'Local\GG-Core-Qwen4-Dev-Serve')
if (-not $m.WaitOne(0)) { exit 3 }
[Environment]::Exit(0)
'@
    powershell.exe -NoProfile -ExecutionPolicy Bypass -File $probe
    if ($LASTEXITCODE -ne 0) { throw 'Could not abandon the launcher mutex' }
    $abandonedLog = Join-Path $root 'after-abandon.log'
    $ErrorActionPreference = 'Continue'
    $out = powershell.exe -NoProfile -ExecutionPolicy Bypass -File $start -LogFile $abandonedLog 2>&1 | Out-String
    $ErrorActionPreference = 'Stop'
    if ($out -match 'A package daemon is starting or running' -or -not [IO.File]::Exists($abandonedLog)) {
        throw "Abandoned launcher mutex blocked a new start: $out"
    }

    $guard = [Threading.Mutex]::new($false, 'Local\GG-Core-Qwen4-Dev-Serve')
    $held = $guard.WaitOne(0)
    if (-not $held) { throw 'Could not take the launcher mutex' }
    $log = Join-Path $root 'second.log'
    # Windows PowerShell 5.1 wraps native stderr in error records; capture it as text.
    $ErrorActionPreference = 'Continue'
    $out = powershell.exe -NoProfile -ExecutionPolicy Bypass -File $start -LogFile $log 2>&1 | Out-String
    $code = $LASTEXITCODE
    $ErrorActionPreference = 'Stop'
    if ($code -eq 0 -or $out -notmatch 'A package daemon is starting or running') {
        throw "Duplicate launcher was not refused: $out"
    }
    if ([IO.File]::Exists($log)) { throw 'Duplicate launcher started the CLI' }
    Write-Host 'PASS'
} finally {
    if ($held) { $guard.ReleaseMutex() }; if ($guard) { $guard.Dispose() }
    $env:USERPROFILE = $savedProfile
    $env:CORE_AUTH_TOKEN = $savedToken
    Remove-Item -LiteralPath $root -Recurse -Force
}
