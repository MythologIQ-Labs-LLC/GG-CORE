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

function Initialize-GgToken {
    # A per-user token in a folder only this user can read. Never printed.
    if (-not (Test-Path $StateDir)) {
        New-Item -ItemType Directory $StateDir | Out-Null
        icacls $StateDir /inheritance:r /grant:r "$($env:USERNAME):(OI)(CI)F" | Out-Null
        if ($LASTEXITCODE -ne 0) {
            [IO.Directory]::Delete($StateDir)
            throw 'Cannot protect the GG-CORE state directory.'
        }
    }
    if (-not (Test-Path $TokenFile)) {
        $bytes = New-Object byte[] 32; $rng = [Security.Cryptography.RandomNumberGenerator]::Create(); $rng.GetBytes($bytes); $rng.Dispose()
        [BitConverter]::ToString($bytes).Replace('-', '').ToLower() | Set-Content $TokenFile -NoNewline -Encoding ascii
    }
}

function Set-GgClientEnv {
    Initialize-GgToken
    $env:CORE_AUTH_TOKEN = (Get-Content $TokenFile -Raw).Trim()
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

# Read chunks, not lines. A PowerShell native pipeline waits for a newline.
function Read-GgStream {
    param([Diagnostics.ProcessStartInfo]$Info, [int]$BudgetMs = 135000)
    $Info.UseShellExecute = $false
    $Info.RedirectStandardOutput = $true
    $Info.RedirectStandardError = $true
    $Info.StandardOutputEncoding = [Text.UTF8Encoding]::new($false, $true)
    $tag = [guid]::NewGuid().ToString('N')
    $Info.EnvironmentVariables['GG_CORE_STREAM_RECEIPT'] = $tag
    $child = [Diagnostics.Process]::new()
    $child.StartInfo = $Info
    $started = $false
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $answer = [Text.StringBuilder]::new()
    $buffer = New-Object char[] 512
    $keyboard = -not [Console]::IsInputRedirected
    try {
        $started = $child.Start()
        if (-not $started) { throw 'Client did not start.' }
        $drain = $child.StandardError.ReadToEndAsync()
        $reader = $child.StandardOutput
        $read = $reader.ReadAsync($buffer, 0, $buffer.Length)
        Write-Host -NoNewline 'Qwen4> '
        while ($true) {
            if ($clock.ElapsedMilliseconds -ge $BudgetMs) { throw 'Stream timed out.' }
            if ($keyboard) {
                try {
                    if ([Console]::KeyAvailable) {
                        if ([Console]::ReadKey($true).Key -eq 'Escape') { return $null }
                    }
                } catch [InvalidOperationException] { $keyboard = $false }
            }
            if (-not $read.Wait(50)) { continue }
            $count = $read.Result
            if ($count -eq 0) { break }
            if ($answer.Length + $count -gt 65536) { throw 'Stream too large.' }
            $chunk = [string]::new($buffer, 0, $count) -replace '[\x00-\x08\x0B-\x1F\x7F-\x9F]', ''
            [void]$answer.Append($chunk)
            Write-Host -NoNewline $chunk
            $read = $reader.ReadAsync($buffer, 0, $buffer.Length)
        }
        $remaining = [Math]::Max(0, [int]($BudgetMs - $clock.ElapsedMilliseconds))
        if (-not $child.WaitForExit($remaining) -or $child.ExitCode -ne 0) { return $null }
        # The CLI writes one final newline after the terminal IPC frame.
        $text = $answer.ToString()
        if (-not $text.EndsWith([string][char]10)) { return $null }
        $text = $text.Substring(0, $text.Length - 1)
        if ([string]::IsNullOrWhiteSpace($text)) { return $null }
        if (-not $drain.Wait(1000)) { return $null }
        $prefix = "gg-core-stream:$tag" + ':'
        $records = @($drain.Result.Split([char]10) | Where-Object { $_.StartsWith($prefix, [StringComparison]::Ordinal) })
        if ($records.Count -ne 1) {
            Write-Warning 'Missing or ambiguous stream metadata. Use gg.ps1 chat with older builds.'
            return $null
        }
        $meta = $records[0].Substring($prefix.Length) | ConvertFrom-Json -ErrorAction Stop
        if ($meta.finish_reason -isnot [string] -or $meta.finish_reason -cnotin 'stop','length' -or
            ($meta.completion_tokens -isnot [int] -and $meta.completion_tokens -isnot [long]) -or
            $meta.completion_tokens -lt 1 -or $meta.completion_tokens -gt 512) { return $null }
        Write-Host (" [{0}, {1} generated tokens]" -f $meta.finish_reason, $meta.completion_tokens)
        return $text
    } finally {
        try {
            if ($started -and -not $child.HasExited) {
                try { $child.Kill() } catch [InvalidOperationException] {}
                [void]$child.WaitForExit(3000)
            }
        } finally {
            $child.Dispose()
            Write-Host ''
        }
    }
}

function Invoke-GgStream {
    param([string]$Cli, [string]$Path)
    $info = [Diagnostics.ProcessStartInfo]::new()
    $info.FileName = $Cli
    $info.WorkingDirectory = $BinDir
    # Only the internally generated file path varies. No prompt on the command line.
    $info.Arguments = 'infer --model qwen4 --messages "' + $Path +
        '" --chat-template qwen4-nothink --max-tokens 512 --timeout-ms 120000 --stream'
    Read-GgStream $info
}

function Get-GgIdleBudget {
    param([string]$Cli)
    $info = [Diagnostics.ProcessStartInfo]::new($Cli, 'status --json')
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $p = [Diagnostics.Process]::Start($info)
    try {
        $output = $p.StandardOutput.ReadToEndAsync()
        $errors = $p.StandardError.BaseStream.CopyToAsync([IO.Stream]::Null)
        if (-not $p.WaitForExit(2000)) { $p.Kill(); return $null }
        if ($p.ExitCode -ne 0 -or -not $output.Wait(500)) { return $null }
        $status = $output.Result | ConvertFrom-Json -ErrorAction Stop
        $r = $status.resources
        if ($null -eq $r.admission_slots_used -or $r.admission_slots_used -ne 0 -or
            $r.admission_slots_limit -ne 1 -or $r.memory_limit_bytes -le 0 -or
            $r.memory_utilization_percent -le 0 -or $r.memory_utilization_percent -gt 100 -or
            $status.scheduler.queue_depth -ne 0 -or @($status.models).Count -ne 1 -or
            $status.models[0].state -ne 'ready') { return $null }
        return "$($r.memory_limit_bytes)/$($r.memory_utilization_percent)"
    } finally { $p.Dispose() }
}

function Wait-GgRecovery {
    param([string]$Cli, [string]$Baseline)
    if (-not $Baseline) { return $false }
    $until = [Diagnostics.Stopwatch]::StartNew()
    $matchesSeen = 0
    while ($until.ElapsedMilliseconds -lt 10000) {
        Start-Sleep -Milliseconds 250
        if ((Get-GgIdleBudget $Cli) -ceq $Baseline) { $matchesSeen++ } else { $matchesSeen = 0 }
        if ($matchesSeen -ge 2) { return $true }
    }
    return $false
}

function Invoke-GgChat {
    param([string]$Cli, [switch]$Stream)
    if ($Stream) { Write-Host 'Streaming enabled. Esc cancels the current client in a console.' }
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
            if ($Stream) {
                try { $baseline = Get-GgIdleBudget $Cli } catch { $baseline = $null }
                try { $answer = Invoke-GgStream $Cli $path }
                catch { $answer = $null }
                if ([string]::IsNullOrWhiteSpace($answer)) {
                    Write-Warning 'Stream incomplete. History unchanged.'
                    try { $idle = Wait-GgRecovery $Cli $baseline } catch { $idle = $false }
                    if ($idle) { Write-Host 'Queue empty, slot free and admission budget restored.' }
                    else { Write-Warning 'Recovery unconfirmed. Check /status before retrying.' }
                } else {
                    $history = $turns + @(@{ role = 'assistant'; content = $answer })
                }
                continue
            }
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

Export-ModuleMember -Function Test-GgReady, Invoke-GgChat, Get-GgModelFiles, Assert-GgShard, Get-GgDaemonEnv, Initialize-GgToken, Set-GgClientEnv -Variable PackageRoot, BinDir, ModelDir, FirstFile, StateDir, TokenFile, PipeName
