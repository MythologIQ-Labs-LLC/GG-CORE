# Run on Windows from the source checkout. No GPU, model or signing required.
$ErrorActionPreference = 'Stop'
$root = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString('N'))
$src = Join-Path $root 'source'
$dst = Join-Path $root 'bin\models\qwen4'
$pkg = Join-Path $PSScriptRoot '..\..\packaging\qwen4-dev'
function Expect-Failure([scriptblock]$Action, [string]$Pattern) {
    try { & $Action } catch {
        if ($_.Exception.Message -match $Pattern) { return }
        throw
    }
    throw "Expected failure matching $Pattern"
}
New-Item -ItemType Directory -Path $root | Out-Null
try {
    New-Item -ItemType Directory -Path $src,$dst | Out-Null
    Copy-Item -LiteralPath (Join-Path $pkg 'scripts') -Destination $root -Recurse
    $install = Join-Path $root 'scripts\Install-Qwen4Model.ps1'
    $start = Join-Path $root 'scripts\Start-GgCore.ps1'
    $m = Get-Content (Join-Path $pkg 'qwen4.manifest.json') -Raw | ConvertFrom-Json
    $b = $m.shards[0].file
    $a = $b.Replace('00002-of-', '00001-of-')
    $first = Join-Path $dst $a
    $second = Join-Path $dst $b
    $inputB = Join-Path $src $b
    [IO.File]::WriteAllText((Join-Path $src $a), 'abc')
    [IO.File]::WriteAllText($inputB, 'def')
    $m.size_bytes = 3
    $m.sha256 = (Get-FileHash (Join-Path $src $a)).Hash
    $m.shards[0].size_bytes = 3
    $m.shards[0].sha256 = (Get-FileHash $inputB).Hash
    $m | ConvertTo-Json -Depth 8 | Set-Content "$first.manifest.json" -Encoding UTF8
    Expect-Failure { & $start } 'Missing Qwen4'
    # A directory at the second destination must fail before publishing the first.
    [void][IO.Directory]::CreateDirectory($second)
    $keep = Join-Path $second 'keep.txt'
    [IO.File]::WriteAllText($keep, 'keep')
    foreach ($copyMode in $true, $false) {
        Expect-Failure { & $install -SourceDir $src -Copy:$copyMode } 'directory occupies'
        if ([IO.File]::Exists($first)) { throw 'Partial install after destination conflict' }
        if ([IO.File]::ReadAllText($keep) -ne 'keep') { throw 'Existing directory changed' }
    }
    [IO.File]::Delete($keep)
    [IO.Directory]::Delete($second)
    [IO.File]::WriteAllText($inputB, 'bad')
    Expect-Failure { & $install -SourceDir $src -Copy } 'SHA256 mismatch'
    if ([IO.File]::Exists($first)) { throw 'First shard published too early' }
    [IO.File]::WriteAllText($inputB, 'def')
    [IO.File]::WriteAllText($first, 'x')
    Expect-Failure { & $start } 'expected 3'
    Expect-Failure { & $install -SourceDir $src } 'expected 3'
    if ([IO.File]::ReadAllText($first) -ne 'x') { throw 'Partial file changed' }
    [IO.File]::Delete($first)
    & $install -SourceDir $src -Copy
    & $install -SourceDir $dst
    [IO.File]::Delete($second)
    & $install -SourceDir $src
    if ([IO.File]::ReadAllText($second) -ne 'def') { throw 'Recovery failed' }
    Write-Host 'PASS'
} finally {
    Remove-Item -LiteralPath $root -Recurse -Force
}
