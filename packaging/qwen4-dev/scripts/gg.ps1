# Run any gg-core-cli client command against the package daemon, for example:
#   .\scripts\gg.ps1 status
#   .\scripts\gg.ps1 infer --model qwen4 --chat-template qwen4-nothink --prompt "Hello"
Import-Module (Join-Path $PSScriptRoot 'GgCoreDev.psm1') -Force
$cli = Join-Path $BinDir 'gg-core-cli.exe'
$oldToken = $env:CORE_AUTH_TOKEN
$oldPipe = $env:GG_CORE_SOCKET_PATH
$oldEncoding = [Console]::OutputEncoding
try {
    $ErrorActionPreference = 'Stop'
    if (-not [IO.File]::Exists($cli)) { throw 'Package CLI missing. Verify the package.' }
    if (-not [IO.File]::Exists($TokenFile)) { throw 'Start-GgCore.ps1 must initialize the daemon first.' }
    Set-GgClientEnv
    $ErrorActionPreference = 'Continue'
    if ($args.Count -eq 2 -and $args[0] -eq 'chat' -and $args[1] -eq '--stream') {
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        Invoke-GgChat $cli -Stream
        exit 0
    }
    if ($args.Count -eq 1 -and $args[0] -in 'chat','ready') {
        [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
        if ($args[0] -eq 'chat') { Invoke-GgChat $cli; exit 0 }
        if (Test-GgReady $cli) { Write-Host 'Qwen4 ready'; exit 0 }
        Write-Warning 'Qwen4 unavailable. Check the daemon window for load progress or startup errors.'
        exit 1
    }
    & $cli @args
    exit $LASTEXITCODE
} finally {
    $env:CORE_AUTH_TOKEN = $oldToken
    $env:GG_CORE_SOCKET_PATH = $oldPipe
    [Console]::OutputEncoding = $oldEncoding
}
