# Run in a fresh PowerShell process. No executable, GPU or model required.
$ErrorActionPreference = 'Stop'
$oldProfile = $env:USERPROFILE
$oldToken = $env:CORE_AUTH_TOKEN
$oldPipe = $env:GG_CORE_SOCKET_PATH
$root = Join-Path ([IO.Path]::GetTempPath()) ('gg startup ' + [guid]::NewGuid().ToString('N'))
$module = $null
function Expect-Error([scriptblock]$Action, [string]$Pattern) {
    try { & $Action } catch {
        if ($_.Exception.Message -match $Pattern) { return }
        throw
    }
    throw "Expected failure: $Pattern"
}
New-Item -ItemType Directory -Path $root | Out-Null
try {
    $env:USERPROFILE = $root
    $env:CORE_AUTH_TOKEN = 'sentinel'
    $env:GG_CORE_SOCKET_PATH = 'sentinel'
    $module = Import-Module (Join-Path $PSScriptRoot '..\..\packaging\qwen4-dev\scripts\GgCoreDev.psm1') -Force -PassThru
    if ($StateDir -ne (Join-Path $root '.gg-core-qwen4-dev')) { throw 'Unexpected state directory' }
    Expect-Error { Set-GgClientEnv } 'missing'
    if ([IO.File]::Exists($TokenFile)) { throw 'Client created a credential' }
    Initialize-GgToken
    Set-GgClientEnv
    $first = $env:CORE_AUTH_TOKEN
    if ($first -cnotmatch '\A[0-9a-f]{64}\z') { throw 'Bad token format' }
    Initialize-GgToken
    Set-GgClientEnv
    if ($env:CORE_AUTH_TOKEN -cne $first) { throw 'Changed credential on restart' }
    [IO.File]::WriteAllText($TokenFile, 'broken')
    Expect-Error { Set-GgClientEnv } 'Invalid auth-token'
    if ($env:CORE_AUTH_TOKEN -cne $first) { throw 'Changed environment on failure' }
    $writer = Open-GgDaemonLog $TokenFile
    try { $writer.WriteLine('fixture') } finally { $writer.Dispose() }
    if ([IO.File]::ReadAllText($TokenFile) -cne 'broken') { throw 'Log damaged existing file' }
    $logs = @(Get-ChildItem -LiteralPath $StateDir -Filter '*.log')
    if ($logs.Count -ne 1 -or [IO.File]::ReadAllText($logs[0].FullName).Trim() -cne 'fixture') {
        throw 'Missing independent log'
    }
    Write-Host 'PASS'
} finally {
    $env:USERPROFILE = $oldProfile
    $env:CORE_AUTH_TOKEN = $oldToken
    $env:GG_CORE_SOCKET_PATH = $oldPipe
    if ($module) { Remove-Module -ModuleInfo $module }
    Remove-Item -LiteralPath $root -Recurse -Force
}
