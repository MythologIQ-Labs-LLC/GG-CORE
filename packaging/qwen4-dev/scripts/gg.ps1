# Run any gg-core-cli client command against the package daemon, for example:
#   .\scripts\gg.ps1 status
#   .\scripts\gg.ps1 infer --model qwen4 --chat-template qwen4-nothink --prompt "Hello"
Import-Module (Join-Path $PSScriptRoot 'GgCoreDev.psm1') -Force
Set-GgClientEnv
& (Join-Path $BinDir 'gg-core-cli.exe') @args
exit $LASTEXITCODE
