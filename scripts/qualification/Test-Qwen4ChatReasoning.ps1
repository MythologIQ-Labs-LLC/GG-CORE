# Run in a fresh Windows PowerShell process. No native executable or model required.
# A reply that reasons and closes with a literal </think> must not poison history: the
# qwen4-nothink template refuses think markers in any turn (#289).
$ErrorActionPreference = 'Stop'
$module = Import-Module (Join-Path $PSScriptRoot '..\..\packaging\qwen4-dev\scripts\GgCoreDev.psm1') -Force -PassThru
$dir = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $dir | Out-Null
try {
    & $module {
        param($dir)
        $script:StateDir = $dir
        $parts = Split-GgReasoning 'plan</think> ready'
        if ($parts[0] -ne 'plan' -or $parts[1] -ne 'ready') { throw 'Split failed' }
        if ((Split-GgReasoning 'plain')[1] -ne 'plain') { throw 'Plain reply changed' }
        if ((Split-GgReasoning 'a</think><think>b')[1] -ne '') { throw 'Open think accepted' }
        if ((Split-GgReasoning '<think>unfinished')[1] -ne '') { throw 'Unclosed reasoning accepted' }
        $replies = @('plan</think>ready', 'only reasoning</think>', '<think>unfinished', 'partial', 'plan</think>cut', 'fine', 'done')
        foreach ($stream in $false, $true) {
            $script:lines = [Collections.Queue]::new()
            foreach ($s in 'one', 'two', 'three', 'four', 'five', 'six', 'seven', '/exit') { $script:lines.Enqueue($s) }
            $script:calls = 0
            $script:validated = 0
            function Read-Host { $script:lines.Dequeue() }
            function Mock-GgCli {
                $global:LASTEXITCODE = 0
                if ($args[0] -eq 'models') { return '{"models":[{"model_id":"qwen4","state":"ready"}]}' }
                $script:calls++
                $path = $args[([array]::IndexOf($args, '--messages') + 1)]
                $stream = [IO.File]::Open($path, 'Open', 'Read', ([IO.FileShare]::ReadWrite -bor [IO.FileShare]::Delete))
                $reader = [IO.StreamReader]::new($stream)
                try { $raw = $reader.ReadToEnd() } finally { $reader.Dispose() }
                if ($raw.Contains('think>')) { throw 'Think marker entered history' }
                $history = ConvertFrom-Json -InputObject $raw
                if ($history.Count -ne @(1, 3, 3, 3, 3, 3, 5)[$script:calls - 1]) { throw "Wrong turn count on call $script:calls" }
                if ($script:calls -gt 1 -and $history[1].content -ne 'ready') { throw 'Answer not kept' }
                if ($script:calls -eq 7 -and $history[3].content -ne 'fine') { throw 'Recovery not kept' }
                $script:validated++
                $out = $replies[$script:calls - 1]
                return (@{ output = $out; completion_tokens = 4; finish_reason = $(if ($script:calls -in 3,4,5) { 'length' } else { 'stop' }) } | ConvertTo-Json -Compress)
            }
            function Get-GgIdleBudget { return $null }
            function Invoke-GgStream {
                param($Cli, $Path)
                $json = Mock-GgCli infer --messages $Path
                $reply = ConvertFrom-Json -InputObject $json
                $source = [Threading.Tasks.TaskCompletionSource[string]]::new()
                $source.SetResult("gg-core-stream:test:$json")
                return Complete-GgStream ($reply.output + "`n") $source.Task 'test'
            }
            if ($stream) { Invoke-GgChat 'Mock-GgCli' -Stream } else { Invoke-GgChat 'Mock-GgCli' }
            if ($script:calls -ne 7 -or $script:validated -ne 7) { throw "Chat ended early (stream=$stream)" }
        }
    } $dir
    if (@(Get-ChildItem -Force -LiteralPath $dir).Count) { throw 'Leaked message file' }
    'PASS'
} finally {
    Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue
}
