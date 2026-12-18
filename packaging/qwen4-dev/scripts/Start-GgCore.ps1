# Start the GG-CORE daemon with the Qwen4 model resident. Runs in this window
# until Ctrl+C. Loading re-hashes both model files (about 37 GB) first.
param([int]$Context = 8192, [string]$LogFile)
if ($LogFile) { $LogFile = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($LogFile) }
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'GgCoreDev.psm1') -Force
if ($Context -notin 8192, 16384, 32768) { throw 'Context must be 8192, 16384 or 32768 (only 8192 is verified).' }
# Cheap checks before creating credentials. Runtime still verifies both hashes.
foreach ($spec in @(Get-GgModelFiles)) {
    Assert-GgShard -Path (Join-Path $ModelDir $spec.file) -Spec $spec
}
Set-GgClientEnv
(Get-GgDaemonEnv -Context $Context).GetEnumerator() | ForEach-Object { Set-Item "env:$($_.Key)" $_.Value }
Push-Location $BinDir
# Windows PowerShell 5.1 turns a native program's stderr into errors; the
# daemon logs to stderr, so do not stop on it.
$ErrorActionPreference = 'Continue'
try {
    $serveArgs = @('serve', '--model', "models/qwen4/$FirstFile", '--model-id', 'qwen4')
    if ($LogFile) { & .\gg-core-cli.exe @serveArgs 2>&1 | ForEach-Object { [IO.File]::AppendAllText($LogFile, "$_`r`n") } }
    else { & .\gg-core-cli.exe @serveArgs }
} finally { Pop-Location }
