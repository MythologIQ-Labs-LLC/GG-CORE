# Run in a fresh PowerShell process. No GPU, model or signing required.
# gg.ps1 ready and ready --wait tell "no daemon" apart from "still loading".
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ('gg ready ' + [guid]::NewGuid().ToString('N'))
$pkg = Join-Path $PSScriptRoot '..\..\packaging\qwen4-dev'
$savedProfile = $env:USERPROFILE
$guard = $null; $held = $false
function Invoke-Gg([string[]]$GgArgs) {
    $ErrorActionPreference = 'Continue'
    $out = powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root 'scripts\gg.ps1') @GgArgs 2>&1 | Out-String
    return @{ code = $LASTEXITCODE; text = $out }
}
New-Item -ItemType Directory -Path (Join-Path $root 'bin'), (Join-Path $root 'profile') | Out-Null
try {
    Copy-Item -LiteralPath (Join-Path $pkg 'scripts') -Destination $root -Recurse
    # A stand-in CLI that fails every client command: the daemon never answers.
    Copy-Item -LiteralPath (Join-Path $env:SystemRoot 'System32\where.exe') (Join-Path $root 'bin\gg-core-cli.exe')
    $env:USERPROFILE = Join-Path $root 'profile'
    $module = Import-Module (Join-Path $root 'scripts\GgCoreDev.psm1') -Force -PassThru
    $r = Invoke-Gg @('ready')
    if ($r.code -ne 1 -or $r.text -notmatch 'Qwen4 not ready' -or
        $r.text -notmatch 'ready --wait' -or $r.text -match 'CategoryInfo|FullyQualifiedErrorId') {
        throw "Unexpected first-start message: $($r.text)"
    }
    if ([IO.File]::Exists($TokenFile)) { throw 'Readiness probe created a token' }
    Initialize-GgToken
    & $module {
        function Test-GgLauncherActive { return $true }
        function Test-GgReady { Start-Sleep -Milliseconds 1100; return $true }
        if (Wait-GgReady 'mock' 1) { throw 'Late readiness accepted' }
    }
    & $module {
        # The launcher takes its mutex 0.5 s after the wait starts, as a script-started launcher can.
        $script:started = [Diagnostics.Stopwatch]::StartNew()
        function Test-GgLauncherActive { return ($script:started.ElapsedMilliseconds -ge 500) }
        function Test-GgReady { return ($script:started.ElapsedMilliseconds -ge 500) }
        if (-not (Wait-GgReady 'mock' 3)) { throw 'Missed delayed launcher' }
    }
    Remove-Module -ModuleInfo $module

    $r = Invoke-Gg @('ready')
    if ($r.code -ne 1 -or $r.text -notmatch 'No daemon is running') { throw "ready without daemon: $($r.text)" }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $r = Invoke-Gg @('ready', '--wait', '30')
    if ($r.code -ne 1 -or $r.text -notmatch 'No daemon is running' -or $clock.Elapsed.TotalSeconds -gt 20) {
        throw "ready --wait without daemon: $($r.text)"
    }
    # A held mutex proves launcher activity only.
    $guard = [Threading.Mutex]::new($false, 'Local\GG-Core-Qwen4-Dev-Serve')
    $held = $guard.WaitOne(0)
    if (-not $held) { throw 'Another package launcher is running; stop it before this test.' }
    $r = Invoke-Gg @('ready')
    if ($r.code -ne 1 -or $r.text -notmatch 'Launcher active, Qwen4 not ready') { throw "ready while loading: $($r.text)" }
    $r = Invoke-Gg @('ready', '--wait', '3')
    if ($r.code -ne 1 -or $r.text -notmatch 'Waiting for Qwen4' -or
        $r.text -match 'model verification takes' -or $r.text -notmatch 'Not ready after 3 s') {
        throw "ready --wait while loading: $($r.text)"
    }
    $r = Invoke-Gg @('ready', '--wait', 'soon')
    if ($r.code -eq 0 -or $r.text -notmatch 'Usage') { throw "bad --wait value accepted: $($r.text)" }
    Write-Host 'PASS'
} finally {
    if ($held) { $guard.ReleaseMutex() }; if ($guard) { $guard.Dispose() }
    $env:USERPROFILE = $savedProfile
    Remove-Item -LiteralPath $root -Recurse -Force
}
