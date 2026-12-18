# Start the GG-CORE daemon with the Qwen4 model resident. Runs in this window
# until Ctrl+C. Loading re-hashes both model files (about 37 GB) first.
param([int]$Context = 8192, [string]$LogFile)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'GgCoreDev.psm1') -Force
if ($Context -notin 8192, 16384, 32768) { throw 'Context must be 8192, 16384 or 32768 (only 8192 is verified).' }
Set-GgClientEnv
(Get-GgDaemonEnv -Context $Context).GetEnumerator() | ForEach-Object { Set-Item "env:$($_.Key)" $_.Value }
Push-Location $BinDir
try {
    $args = @('serve', '--model', "models/qwen4/$FirstFile", '--model-id', 'qwen4')
    if ($LogFile) { & .\gg-core-cli.exe @args *>> $LogFile } else { & .\gg-core-cli.exe @args }
} finally { Pop-Location }
