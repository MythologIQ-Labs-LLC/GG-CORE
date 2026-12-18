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

function Invoke-GgChat {
    param([string]$Cli)
    if (-not (Test-GgReady $Cli)) {
        throw 'Qwen4 is not ready. Start the daemon in its own window, then run gg.ps1 ready.'
    }
    $history = @()
    Write-Host 'Local Qwen4. /new clears history, /status checks the daemon, /exit leaves it running.'
    while ($true) {
        $line = Read-Host 'You'
        if ($null -eq $line -or $line -eq '/exit') { return }
        if ([string]::IsNullOrWhiteSpace($line)) { continue }
        if ($line -eq '/new') { $history = @(); Write-Host 'History cleared.'; continue }
        if ($line -eq '/status') { & $Cli status; continue }
        $turns = $history + @(@{ role = 'user'; content = $line })
        $json = ConvertTo-Json -InputObject $turns -Depth 5 -Compress
        $bytes = [Text.Encoding]::UTF8.GetBytes($json)
        if ($bytes.Length -gt 65536) {
            Write-Warning 'Conversation exceeds 64 KiB. Use /new or shorten the message.'
            continue
        }
        $path = Join-Path $StateDir ([guid]::NewGuid().ToString('N') + '.json')
        $file = [IO.FileStream]::new($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write,
            [IO.FileShare]::Read, 4096, [IO.FileOptions]::DeleteOnClose)
        try {
            $file.Write($bytes, 0, $bytes.Length)
            $file.Flush()
            $global:LASTEXITCODE = 1
            $raw = & $Cli infer --model qwen4 --messages $path --chat-template qwen4-nothink --max-tokens 512 --timeout-ms 120000 --json
            $code = $LASTEXITCODE
        } finally { $file.Dispose() }
        if ($code -ne 0) {
            Write-Warning 'Request failed. History unchanged. Try /status or /new.'
            continue
        }
        try { $reply = ($raw -join [Environment]::NewLine) | ConvertFrom-Json -ErrorAction Stop }
        catch { Write-Warning 'Invalid response. History unchanged.'; continue }
        if ($reply.output -isnot [string] -or [string]::IsNullOrWhiteSpace($reply.output) -or
            $reply.finish_reason -notin 'stop','length' -or ($reply.completion_tokens -isnot [int] -and $reply.completion_tokens -isnot [long]) -or
            $reply.completion_tokens -lt 1) {
            Write-Warning 'No completed answer. History unchanged.'
            continue
        }
        if ($reply.finish_reason -eq 'length') { Write-Warning 'Answer reached the 512-token limit.' }
        $history = $turns + @(@{ role = 'assistant'; content = $reply.output })
        Write-Host ('Qwen4> ' + ($reply.output -replace '[\x00-\x08\x0B-\x1F\x7F-\x9F]', ''))
    }
}

Export-ModuleMember -Function Open-GgDaemonLog, Test-GgReady, Invoke-GgChat, Get-GgModelFiles, Assert-GgShard, Get-GgDaemonEnv, Initialize-GgToken, Set-GgClientEnv -Variable PackageRoot, BinDir, ModelDir, FirstFile, StateDir, TokenFile, PipeName
