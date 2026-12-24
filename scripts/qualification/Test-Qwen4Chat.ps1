# Run in a fresh Windows PowerShell process. No native executable or model required.
$ErrorActionPreference = 'Stop'
$module = Import-Module (Join-Path $PSScriptRoot '..\..\packaging\qwen4-dev\scripts\GgCoreDev.psm1') -Force -PassThru
$dir = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    & $module {
        param($dir)
        $script:StateDir = $dir
        $script:lines = [Collections.Queue]::new()
        foreach ($s in @(('caf' + [char]233),'unsent','bad','again','/new','fresh','/exit')) { $script:lines.Enqueue($s) }
        $script:calls = 0
        function Read-Host {
            $line = $script:lines.Dequeue()
            $script:StateDir = $dir
            if ($line -eq 'unsent') { $script:StateDir = Join-Path $dir 'missing' }
            return $line
        }
        function Mock-GgCli {
            $global:LASTEXITCODE = 0
            if ($args[0] -eq 'models') {
                return '{"models":[{"model_id":"qwen4","state":"ready"}]}'
            }
            $script:calls++
            $path = $args[([array]::IndexOf($args, '--messages') + 1)]
            $stream = [IO.File]::Open($path, 'Open', 'Read', ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
            $reader = [IO.StreamReader]::new($stream)
            try { $raw = $reader.ReadToEnd() } finally { $reader.Dispose() }
            if ($raw.Contains('unsent')) { throw 'Failed local write entered history' }
            if (-not $raw.StartsWith('[')) { throw 'Expected an array' }
            # Windows PowerShell 5.1 emits a JSON array as one pipeline object; bind it directly.
            $history = ConvertFrom-Json -InputObject $raw
            if ($history.Count -ne @(1,3,3,1)[$script:calls - 1]) { throw 'Wrong turn count' }
            if ($script:calls -eq 1 -and $history[0].content -ne ('caf' + [char]233)) { throw 'Unicode lost' }
            if ($script:calls -eq 2) { return '{"output":"partial","completion_tokens":1,"finish_reason":"deadline"}' }
            if ($script:calls -eq 3 -and $raw.Contains('partial')) { throw 'Retained failed turn' }
            return '{"output":"answer","completion_tokens":1,"finish_reason":"stop"}'
        }
        Invoke-GgChat 'Mock-GgCli'
        if ($script:calls -ne 4 -or @(Get-ChildItem -Force -LiteralPath $dir).Count) { throw 'Incomplete chat or leaked file' }
        # Drive the same history and file assertions through the streaming branch.
        $script:polls = 0
        function Get-GgIdleBudget {
            $script:polls++
            if ($script:polls -eq 2) { return $null }
            return '100/20'
        }
        if (-not (Wait-GgRecovery 'mock' '100/20') -or $script:polls -ne 4) { throw 'Premature recovery' }
        if (Wait-GgRecovery 'mock' '') { throw 'Missing baseline accepted' }
        function Invoke-GgStream {
            param($Cli, $Path)
            try { $reply = Mock-GgCli infer --messages $Path | ConvertFrom-Json }
            catch { $script:mockFailed = $true; throw }
            if ($reply.finish_reason -eq 'stop') { return $reply.output }
        }
        foreach ($s in @(('caf' + [char]233),'unsent','bad','again','/new','fresh','/exit')) { $script:lines.Enqueue($s) }
        $script:calls = 0
        Invoke-GgChat 'Mock-GgCli' -Stream
        if ($script:mockFailed -or $script:calls -ne 4 -or @(Get-ChildItem -Force -LiteralPath $dir).Count) { throw 'Stream history or cleanup failed' }

        # Exercise actual redirected pipes with a tiny local producer.
        $producer = Join-Path $dir 'producer.ps1'
        @'
param([string]$Mode)
if ($Mode -eq 'stall') { Start-Sleep -Seconds 20; exit 0 }
[Console]::Error.Write(('x' * 131072))
$out = [Console]::OpenStandardOutput()
$out.WriteByte(195)
$out.Flush()
Start-Sleep -Milliseconds 80
$out.WriteByte(169)
$out.WriteByte(27)
if ($Mode -ne 'truncated') { $out.WriteByte(10) }
$out.Flush()
$reason = if ($Mode -in 'cancelled','deadline','length') { $Mode } else { 'stop' }
$record = 'gg-core-stream:' + $env:GG_CORE_STREAM_RECEIPT + ':' +
    (@{finish_reason=$reason;completion_tokens=1} | ConvertTo-Json -Compress)
if ($Mode -ne 'missing') { [Console]::Error.WriteLine(); [Console]::Error.WriteLine($record) }
if ($Mode -eq 'duplicate') { [Console]::Error.WriteLine($record) }
if ($Mode -eq 'error') { exit 1 }
'@ | Set-Content -LiteralPath $producer -Encoding Ascii
        $info = [Diagnostics.ProcessStartInfo]::new()
        $info.FileName = (Get-Process -Id $PID).Path
        foreach ($mode in @('ok','length','cancelled','deadline','missing','duplicate','error','truncated','stall')) {
            $info.Arguments = '-NoProfile -NonInteractive -File "' + $producer + '" ' + $mode
            if ($mode -eq 'stall') {
                try { Read-GgStream $info 500; throw 'Timeout missed' }
                catch { if ($_.Exception.Message -ne 'Stream timed out.') { throw } }
                continue
            }
            $answer = Read-GgStream $info 10000
            if ($mode -eq 'length') {
                if ($answer -isnot [string] -or $answer.Length -ne 0) { throw 'Truncated stream entered history' }
            } elseif ($mode -eq 'ok') {
                if ($answer -cne [string][char]233) { throw 'UTF-8 or control filtering failed' }
            } elseif ($null -ne $answer) { throw 'Incomplete stream accepted' }
        }
    } $dir
    Write-Host 'PASS'
} finally {
    Remove-Module -ModuleInfo $module
    Remove-Item -LiteralPath $dir -Recurse -Force
}
