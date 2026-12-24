# Chat and streaming helpers for GgCoreDev.psm1 (#289). Dot-sourced by the module;
# not a standalone script.

$GgControlChars = '[\x00-\x08\x0B-\x1F\x7F-\x9F]'

# Copy stdout chunks to the console until EOF. $false when Escape cancels.
function Receive-GgChunks {
    param($Reader, [Text.StringBuilder]$Answer, [Diagnostics.Stopwatch]$Clock, [int]$BudgetMs)
    $buffer = New-Object char[] 512
    $keyboard = -not [Console]::IsInputRedirected
    $read = $Reader.ReadAsync($buffer, 0, $buffer.Length)
    while ($true) {
        if ($Clock.ElapsedMilliseconds -ge $BudgetMs) { throw 'Stream timed out.' }
        if ($keyboard) {
            try {
                if ([Console]::KeyAvailable -and [Console]::ReadKey($true).Key -eq 'Escape') { return $false }
            } catch [InvalidOperationException] { $keyboard = $false }
        }
        if (-not $read.Wait(50)) { continue }
        $count = $read.Result
        if ($count -eq 0) { return $true }
        if ($Answer.Length + $count -gt 65536) { throw 'Stream too large.' }
        $chunk = [string]::new($buffer, 0, $count) -replace $GgControlChars, ''
        [void]$Answer.Append($chunk)
        Write-Host -NoNewline $chunk
        $read = $Reader.ReadAsync($buffer, 0, $buffer.Length)
    }
}

# The answer only counts with exactly one tagged terminal receipt of a stop or
# length finish. The CLI writes one final newline after the terminal IPC frame.
function Complete-GgStream {
    param([string]$Text, $Drain, [string]$Tag)
    if (-not $Text.EndsWith([string][char]10)) { return $null }
    $Text = $Text.Substring(0, $Text.Length - 1)
    if ([string]::IsNullOrWhiteSpace($Text) -or -not $Drain.Wait(1000)) { return $null }
    $prefix = "gg-core-stream:$Tag" + ':'
    $records = @($Drain.Result.Split([char]10) | Where-Object { $_.StartsWith($prefix, [StringComparison]::Ordinal) })
    if ($records.Count -ne 1) {
        Write-Warning 'Missing or ambiguous stream metadata. Use gg.ps1 chat with older builds.'
        return $null
    }
    $meta = $records[0].Substring($prefix.Length) | ConvertFrom-Json -ErrorAction Stop
    if ($meta.finish_reason -isnot [string] -or $meta.finish_reason -cnotin 'stop','length' -or
        ($meta.completion_tokens -isnot [int] -and $meta.completion_tokens -isnot [long]) -or
        $meta.completion_tokens -lt 1 -or $meta.completion_tokens -gt 512) { return $null }
    Write-Host (" [{0}, {1} generated tokens]" -f $meta.finish_reason, $meta.completion_tokens)
    # Empty string distinguishes displayed truncation from an interrupted stream.
    if ($meta.finish_reason -ceq 'length') { return '' }
    return $Text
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
    try {
        $started = $child.Start()
        if (-not $started) { throw 'Client did not start.' }
        $drain = $child.StandardError.ReadToEndAsync()
        Write-Host -NoNewline 'Qwen4> '
        if (-not (Receive-GgChunks $child.StandardOutput $answer $clock $BudgetMs)) { return $null }
        $remaining = [Math]::Max(0, [int]($BudgetMs - $clock.ElapsedMilliseconds))
        if (-not $child.WaitForExit($remaining) -or $child.ExitCode -ne 0) { return $null }
        return Complete-GgStream $answer.ToString() $drain $tag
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

# One streamed turn. Returns the answer, or $null after reporting recovery.
function Send-GgStreamTurn {
    param([string]$Cli, [string]$Path)
    try { $baseline = Get-GgIdleBudget $Cli } catch { $baseline = $null }
    try { $answer = Invoke-GgStream $Cli $Path } catch { $answer = $null }
    if ($answer -is [string] -and $answer.Length -eq 0) {
        Write-Warning 'Token limit reached. Partial reply displayed. History unchanged.'
        return $null
    }
    if (-not [string]::IsNullOrWhiteSpace($answer)) { return $answer }
    Write-Warning 'Stream incomplete. History unchanged.'
    try { $idle = Wait-GgRecovery $Cli $baseline } catch { $idle = $false }
    if ($idle) { Write-Host 'Queue empty, slot free and admission budget restored.' }
    else { Write-Warning 'Recovery unconfirmed. Check /status before retrying.' }
    return $null
}

# Qwen4 sometimes reasons even with reasoning off and closes it with a literal </think>.
# The template refuses think markers inside history, so only the answer after the last
# marker is kept. Returns @(reasoning, answer); the answer is '' when none follows.
function Split-GgReasoning {
    param([string]$Text)
    $at = $Text.LastIndexOf('</think>')
    if ($at -lt 0) {
        # A truncated reasoning block must not enter the next prompt.
        if ($Text.Contains('<think>')) { return @($Text, '') }
        return @('', $Text)
    }
    $answer = $Text.Substring($at + 8).Trim()
    if ($answer.Contains('<think>')) { $answer = '' }
    return @($Text.Substring(0, $at).Trim(), $answer)
}

# One ordinary turn. Returns the printed answer, or $null with a warning.
function Send-GgJsonTurn {
    param([string]$Cli, [string]$Path)
    $global:LASTEXITCODE = 1
    $raw = & $Cli infer --model qwen4 --messages $Path --chat-template qwen4-nothink --max-tokens 512 --timeout-ms 120000 --json
    if ($LASTEXITCODE -ne 0) { Write-Warning 'Request failed. History unchanged. Try /status or /new.'; return $null }
    try { $reply = ($raw -join [Environment]::NewLine) | ConvertFrom-Json -ErrorAction Stop }
    catch { Write-Warning 'Invalid response. History unchanged.'; return $null }
    if ($reply.output -isnot [string] -or [string]::IsNullOrWhiteSpace($reply.output) -or
        $reply.finish_reason -notin 'stop','length' -or ($reply.completion_tokens -isnot [int] -and $reply.completion_tokens -isnot [long]) -or
        $reply.completion_tokens -lt 1) {
        Write-Warning 'No completed answer. History unchanged.'
        return $null
    }
    $reasoning, $answer = Split-GgReasoning $reply.output
    if ($reasoning) { Write-Host ('(reasoning) ' + ($reasoning -replace $GgControlChars, '')) -ForegroundColor DarkGray }
    if ($answer) { Write-Host ('Qwen4> ' + ($answer -replace $GgControlChars, '')) }
    if ($reply.finish_reason -eq 'length') {
        Write-Warning 'Token limit reached. Partial reply displayed. History unchanged.'
        return $null
    }
    return $reply.output
}

# Send the conversation through a private file that is deleted on close.
function Send-GgTurn {
    param([string]$Cli, $Turns, [switch]$Stream)
    $json = ConvertTo-Json -InputObject $Turns -Depth 5 -Compress
    $bytes = [Text.Encoding]::UTF8.GetBytes($json)
    if ($bytes.Length -gt 65536) {
        Write-Warning 'Conversation exceeds 64 KiB. Use /new or shorten the message.'
        return $null
    }
    $file = $null
    try {
        try {
            $path = Join-Path $StateDir ([guid]::NewGuid().ToString('N') + '.json') -ErrorAction Stop
            $file = [IO.FileStream]::new($path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write,
                [IO.FileShare]::Read, 4096, [IO.FileOptions]::DeleteOnClose)
            $file.Write($bytes, 0, $bytes.Length)
            $file.Flush()
        } catch {
            Write-Warning 'Message not sent. Check free space and write access to the state directory, then retry. History unchanged.'
            return $null
        }
        if ($Stream) { return Send-GgStreamTurn $Cli $path }
        return Send-GgJsonTurn $Cli $path
    } finally { if ($null -ne $file) { $file.Dispose() } }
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
        $answer = Send-GgTurn $Cli $turns -Stream:$Stream
        # Only a completed answer enters history; failures leave it unchanged.
        if ([string]::IsNullOrWhiteSpace($answer)) { continue }
        $answer = (Split-GgReasoning $answer)[1]
        if ($answer) { $history = $turns + @(@{ role = 'assistant'; content = $answer }) }
        else { Write-Warning 'The reply held only reasoning, no answer. History unchanged.' }
    }
}
