# Shared settings for the GG-CORE Qwen4 development package (#289). DEV only.
$PackageRoot = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $PackageRoot 'bin'
$ModelDir = Join-Path $BinDir 'models\qwen4'
$FirstFile = 'Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf'
$StateDir = Join-Path $env:USERPROFILE '.gg-core-qwen4-dev'
$TokenFile = Join-Path $StateDir 'auth-token'
$PipeName = '\\.\pipe\gg-core-qwen4-dev'

function Get-GgDaemonEnv {
    param([int]$Context = 8192)
    @{
        GG_CORE_N_CTX = "$Context"; GG_CORE_MAX_CONTEXT = "$Context"; GG_CORE_MAX_CONTEXT_TOKENS = "$Context"
        GG_CORE_N_GPU_LAYERS = '99'; GG_CORE_MOE_EXPERTS = 'cpu'; GG_CORE_MAX_CONCURRENT = '1'
        GG_CORE_N_THREADS = '0'; GG_CORE_MAX_TOTAL_MEMORY = "$(48GB)"
    }
}

# OpenMP wait policy for the daemon child (#184 R3). Set only in the environment the
# child inherits at creation: an absent operator setting becomes PASSIVE here; any
# operator value, including an empty one, passes through unchanged. Returns the origin
# ('launcher' or 'operator') and never reads the value back out. Presence is tested on
# the environment block (names compared case-insensitively, as Windows does), because
# GetEnvironmentVariable reports an empty value as absent.
function Set-GgOmpWaitPolicy {
    $names = [Environment]::GetEnvironmentVariables().Keys
    if (@($names | Where-Object { $_ -eq 'OMP_WAIT_POLICY' }).Count) { return 'operator' }
    [Environment]::SetEnvironmentVariable('OMP_WAIT_POLICY', 'PASSIVE')
    'launcher'
}

function Open-GgDaemonLog {
    param([string]$LogFile)
    if ([IO.File]::Exists($LogFile)) {
        $id = [guid]::NewGuid().ToString('N').Substring(0, 8)
        $LogFile = "$LogFile.$id.log"
    }
    $logStream = [IO.File]::Open($LogFile, 'CreateNew', 'Write', 'Read')
    try { $writer = [IO.StreamWriter]::new($logStream, [Text.UTF8Encoding]::new($false)) }
    catch { $logStream.Dispose(); throw }
    try { $writer.AutoFlush = $true } catch { $writer.Dispose(); throw }
    Write-Host "Daemon log: $LogFile"
    return $writer
}

function Write-GgStopResult {
    param([int]$Code)
    if ($Code -eq 0) { Write-Host 'GG-CORE stopped cleanly.'; return }
    Write-Warning "Daemon exited ($Code). Check the log, verify the package and retry Start-GgCore.ps1."
}

function Complete-GgInterrupted {
    # PowerShell ends a Ctrl+C-stopped script with exit code 1 whatever the daemon did.
    # When this process exists only to run the launcher, exit with the daemon's code.
    param([int]$Code)
    Write-GgStopResult $Code
    $argv = @([Environment]::GetCommandLineArgs() | Select-Object -Skip 1)
    $dedicated = @($argv | Where-Object { $_ -match '^[-/](File|Command|f|c)$' }).Count -gt 0
    if ($dedicated -and -not @($argv | Where-Object { $_ -match '^[-/]NoExit$' })) {
        [Environment]::Exit($Code)
    }
    $global:LASTEXITCODE = $Code
}

function Initialize-GgToken {
    # A per-user token in a folder only this user can read. Never printed.
    if (-not (Test-Path -LiteralPath $StateDir)) {
        New-Item -ItemType Directory $StateDir | Out-Null
        icacls $StateDir /inheritance:r /grant:r "$($env:USERNAME):(OI)(CI)F" | Out-Null
        if ($LASTEXITCODE -ne 0) {
            [IO.Directory]::Delete($StateDir)
            throw 'Cannot protect the GG-CORE state directory.'
        }
    }
    if (-not [IO.File]::Exists($TokenFile)) {
        $bytes = New-Object byte[] 32
        $rng = [Security.Cryptography.RandomNumberGenerator]::Create()
        try { $rng.GetBytes($bytes) } finally { $rng.Dispose() }
        $hex = [BitConverter]::ToString($bytes).Replace('-', '').ToLowerInvariant()
        $tmp = Join-Path $StateDir ([guid]::NewGuid().ToString('N') + '.tmp')
        $stream = [IO.File]::Open($tmp, 'CreateNew', 'Write', 'None')
        try {
            try { $stream.Write([Text.Encoding]::ASCII.GetBytes($hex), 0, 64) }
            finally { $stream.Dispose() }
            [IO.File]::Move($tmp, $TokenFile)
        } finally { [IO.File]::Delete($tmp) }
    }
}

function Set-GgClientEnv {
    if (-not [IO.File]::Exists($TokenFile)) {
        throw 'Authentication token missing. Start the package daemon first.'
    }
    $token = [IO.File]::ReadAllText($TokenFile).Trim()
    if ($token -cnotmatch '\A[0-9a-f]{64}\z') {
        throw 'Invalid auth-token. Stop the daemon, move the damaged file aside and restart.'
    }
    $env:CORE_AUTH_TOKEN = $token
    $env:GG_CORE_SOCKET_PATH = $PipeName
}

function Get-GgModelFiles {
    $path = Join-Path $ModelDir "$FirstFile.manifest.json"
    $manifest = Get-Content -LiteralPath $path -Raw | ConvertFrom-Json
    $second = $FirstFile.Replace('00001-of-', '00002-of-')
    if ($manifest.model_id -cne 'qwen4' -or @($manifest.shards).Count -ne 1 -or
        $manifest.shards[0].file -cne $second) { throw 'Unexpected Qwen4 shard inventory.' }
    foreach ($item in @($manifest, $manifest.shards[0])) {
        if (($item.size_bytes -isnot [long] -and $item.size_bytes -isnot [int]) -or
            $item.size_bytes -le 0 -or $item.sha256 -isnot [string] -or
            $item.sha256 -notmatch '\A[0-9a-f]{64}\z') { throw 'Invalid Qwen4 manifest.' }
    }
    @{ file = $FirstFile; size_bytes = $manifest.size_bytes; sha256 = $manifest.sha256 }
    @{ file = $second; size_bytes = $manifest.shards[0].size_bytes; sha256 = $manifest.shards[0].sha256 }
}

function Assert-GgShard {
    param([string]$Path, [hashtable]$Spec, [switch]$Hash)
    if (-not [IO.File]::Exists($Path)) {
        throw "Missing $($Spec.file). Run Install-Qwen4Model.ps1 with the complete model."
    }
    $actual = ([IO.FileInfo]::new($Path)).Length
    if ($actual -ne $Spec.size_bytes) {
        throw "$Path has $actual bytes, expected $($Spec.size_bytes). Preserve incomplete files outside the model directory before retrying."
    }
    if ($Hash -and (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash -ne $Spec.sha256) {
        throw "SHA256 mismatch: $Path. Preserve the suspect file separately and verify the source."
    }
}

function Test-GgReady {
    param([string]$Cli)
    $global:LASTEXITCODE = 1
    $raw = & $Cli models list --json 2>$null
    if ($LASTEXITCODE -ne 0) { return $false }
    try {
        $report = ($raw -join [Environment]::NewLine) | ConvertFrom-Json -ErrorAction Stop
        $ready = @($report.models | Where-Object {
            ($_.model_id -eq 'qwen4' -or (-not $_.model_id -and $_.name -eq 'qwen4')) -and $_.state -eq 'ready'
        })
        return ($ready.Count -eq 1)
    } catch { return $false }
}

function Test-GgLauncherActive {
    # True while a package launcher in this session holds the serve mutex.
    $m = [Threading.Mutex]::new($false, 'Local\GG-Core-Qwen4-Dev-Serve')
    try {
        try { $free = $m.WaitOne(0) } catch [Threading.AbandonedMutexException] { $free = $true }
        if ($free) { $m.ReleaseMutex() }
        return -not $free
    } finally { $m.Dispose() }
}

function Wait-GgReady {
    param([string]$Cli, [int]$Seconds = 600, [switch]$InitializeClient)
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $next = 0
    $budgetMs = [long]$Seconds * 1000
    while ($clock.ElapsedMilliseconds -lt $budgetMs) {
        # The foreground launcher may still be starting or creating its first token.
        $active = Test-GgLauncherActive
        if (-not $active -and $clock.ElapsedMilliseconds -lt 1500) {
            $left = $budgetMs - $clock.ElapsedMilliseconds
            if ($left -gt 0) { Start-Sleep -Milliseconds ([int][Math]::Min(100L, $left)) }
            continue
        }
        if ($InitializeClient -and [IO.File]::Exists($TokenFile)) {
            Set-GgClientEnv
            $InitializeClient = $false
        }
        $ready = -not $InitializeClient -and (Test-GgReady $Cli)
        if ($clock.ElapsedMilliseconds -ge $budgetMs) { break }
        if ($ready) { Write-Host "Qwen4 ready after $([int]$clock.Elapsed.TotalSeconds) s"; return $true }
        if (-not (Test-GgLauncherActive)) {
            Write-Warning 'No daemon is running. Start it in another window: .\scripts\Start-GgCore.ps1 -LogFile .\daemon.log'
            return $false
        }
        if ($clock.Elapsed.TotalSeconds -ge $next) {
            Write-Host "Waiting for Qwen4 ($([int]$clock.Elapsed.TotalSeconds) s elapsed). Check gg.ps1 models list if the model was unloaded."
            $next += 10
        }
        $remaining = $budgetMs - $clock.ElapsedMilliseconds
        if ($remaining -gt 0) { Start-Sleep -Milliseconds ([int][Math]::Min(2000L, $remaining)) }
    }
    Write-Warning "Not ready after $Seconds s. Check the daemon window or its log for load-phase lines or errors."
    return $false
}

# Chat and streaming helpers live in GgCoreChat.ps1 (Section 4 Razor); dot-sourced
# so they share this module's scope and exports.
. (Join-Path $PSScriptRoot 'GgCoreChat.ps1')

Export-ModuleMember -Function Set-GgOmpWaitPolicy, Wait-GgReady, Test-GgLauncherActive, Write-GgStopResult, Complete-GgInterrupted, Open-GgDaemonLog, Test-GgReady, Invoke-GgChat, Get-GgModelFiles, Assert-GgShard, Get-GgDaemonEnv, Initialize-GgToken, Set-GgClientEnv -Variable PackageRoot, BinDir, ModelDir, FirstFile, StateDir, TokenFile, PipeName
