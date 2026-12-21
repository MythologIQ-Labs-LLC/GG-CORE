# Run any gg-core-cli client command against the package daemon, for example:
#   .\scripts\gg.ps1 status
#   .\scripts\gg.ps1 ready --wait        (wait for the model to finish loading)
#   .\scripts\gg.ps1 infer --model qwen4 --chat-template qwen4-nothink --prompt "Hello"
Import-Module (Join-Path $PSScriptRoot 'GgCoreDev.psm1') -Force
$cli = Join-Path $BinDir 'gg-core-cli.exe'
$oldToken = $env:CORE_AUTH_TOKEN
$oldPipe = $env:GG_CORE_SOCKET_PATH
$oldEncoding = [Console]::OutputEncoding
try {
    $ErrorActionPreference = 'Stop'
    if (-not [IO.File]::Exists($cli)) { throw 'Package CLI missing. Verify the package.' }
    if ($args.Count -in 2, 3 -and $args[0] -eq 'ready' -and $args[1] -eq '--wait') {
        $limit = 600
        if ($args.Count -eq 3 -and -not [int]::TryParse([string]$args[2], [ref]$limit)) {
            throw 'Usage: gg.ps1 ready --wait [seconds]'
        }
        if ($limit -le 0) { throw 'Wait seconds must be positive.' }
        $ErrorActionPreference = 'Continue'
        if (Wait-GgReady $cli $limit -InitializeClient) { exit 0 } else { exit 1 }
    }
    if (-not [IO.File]::Exists($TokenFile)) {
        if ($args.Count -eq 1 -and $args[0] -eq 'ready') {
            Write-Warning 'Qwen4 not ready. Start .\scripts\Start-GgCore.ps1 in another window, then run .\scripts\gg.ps1 ready --wait.'
            exit 1
        }
        throw 'Start-GgCore.ps1 must initialize the daemon first.'
    }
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
        if (Test-GgLauncherActive) { Write-Warning 'Launcher active, Qwen4 not ready. Check gg.ps1 models list. If unloaded, restart the launcher. During startup use gg.ps1 ready --wait.' }
        else { Write-Warning 'No daemon is running. Start it in another window: .\scripts\Start-GgCore.ps1 -LogFile .\daemon.log' }
        exit 1
    }
    & $cli @args
    exit $LASTEXITCODE
} finally {
    $env:CORE_AUTH_TOKEN = $oldToken
    $env:GG_CORE_SOCKET_PATH = $oldPipe
    [Console]::OutputEncoding = $oldEncoding
}
