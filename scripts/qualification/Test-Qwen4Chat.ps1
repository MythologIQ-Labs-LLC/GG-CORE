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
        foreach ($s in @(('caf' + [char]233),'bad','again','/new','fresh','/exit')) { $script:lines.Enqueue($s) }
        $script:calls = 0
        function Read-Host { $script:lines.Dequeue() }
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
    } $dir
    Write-Host 'PASS'
} finally {
    Remove-Module -ModuleInfo $module
    Remove-Item -LiteralPath $dir -Recurse -Force
}
