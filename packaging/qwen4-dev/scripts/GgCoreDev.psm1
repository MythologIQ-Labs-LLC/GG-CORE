# Shared settings for the GG-CORE Qwen4 development package (#289). DEV only.
$PackageRoot = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $PackageRoot 'bin'
$ModelDir = Join-Path $BinDir 'models\qwen4'
$FirstFile = 'Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf'
$StateDir = Join-Path $env:USERPROFILE '.gg-core-qwen4-dev'
$TokenFile = Join-Path $StateDir 'auth-token'
$PipeName = '\\.\pipe\gg-core-qwen4-dev'

function Get-GgDaemonEnv {
    param([int]$Context = 8192)
    @{
        GG_CORE_N_CTX = "$Context"; GG_CORE_MAX_CONTEXT = "$Context"; GG_CORE_MAX_CONTEXT_TOKENS = "$Context"
        GG_CORE_N_GPU_LAYERS = '99'; GG_CORE_MOE_EXPERTS = 'cpu'; GG_CORE_MAX_CONCURRENT = '1'
        GG_CORE_N_THREADS = '0'; GG_CORE_MAX_TOTAL_MEMORY = "$(48GB)"
    }
}

function Initialize-GgToken {
    # A per-user token in a folder only this user can read. Never printed.
    if (-not (Test-Path $StateDir)) {
        New-Item -ItemType Directory $StateDir | Out-Null
        icacls $StateDir /inheritance:r /grant:r "$($env:USERNAME):(OI)(CI)F" | Out-Null
    }
    if (-not (Test-Path $TokenFile)) {
        $bytes = New-Object byte[] 32; $rng = [Security.Cryptography.RandomNumberGenerator]::Create(); $rng.GetBytes($bytes); $rng.Dispose()
        [BitConverter]::ToString($bytes).Replace('-', '').ToLower() | Set-Content $TokenFile -NoNewline -Encoding ascii
    }
}

function Set-GgClientEnv {
    Initialize-GgToken
    $env:CORE_AUTH_TOKEN = (Get-Content $TokenFile -Raw).Trim()
    $env:GG_CORE_SOCKET_PATH = $PipeName
}

Export-ModuleMember -Function Get-GgDaemonEnv, Initialize-GgToken, Set-GgClientEnv -Variable PackageRoot, BinDir, ModelDir, FirstFile, StateDir, TokenFile, PipeName
