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
$settings = Get-GgDaemonEnv -Context $Context
$previous = @{}
foreach ($key in @($settings.Keys) + @('CORE_AUTH_TOKEN','GG_CORE_SOCKET_PATH','GG_CORE_DEV_LOG')) {
    $previous[$key] = [Environment]::GetEnvironmentVariable($key)
}
$guard = [Threading.Mutex]::new($false, 'Local\GG-Core-Qwen4-Dev-Serve')
$held = $false
$writer = $null
$launched = $false
$finished = $false
$ompOrigin = $null
try {
    try { $held = $guard.WaitOne(0) }
    catch [Threading.AbandonedMutexException] { $held = $true }
    if (-not $held) { throw 'A package daemon is starting or running. Check gg.ps1 ready in a second window.' }
    if (-not [IO.File]::Exists((Join-Path $BinDir 'gg-core-cli.exe'))) {
        throw 'Package CLI missing. Verify the package.'
    }
    Initialize-GgToken
    Set-GgClientEnv
    if ($LogFile) {
        # Never overwrite an existing file: Open-GgDaemonLog picks a new name if needed.
        $writer = Open-GgDaemonLog $LogFile
        $env:GG_CORE_DEV_LOG = $writer.BaseStream.Name
        $writer.Dispose(); $writer = $null
    }
    foreach ($key in $settings.Keys) { Set-Item "env:$key" $settings[$key] }
    $ompOrigin = Set-GgOmpWaitPolicy
    if ($ompOrigin -eq 'launcher') { Write-Host 'OpenMP wait policy: requested=passive origin=launcher' }
    else { Write-Host 'OpenMP wait policy: origin=operator (passed through unchanged)' }
    Push-Location -LiteralPath $BinDir
    try {
        $serveArgs = @('serve', '--model', "models/qwen4/$FirstFile", '--model-id', 'qwen4')
        $ErrorActionPreference = 'Continue'
        $global:LASTEXITCODE = 1
        $launched = $true
        Write-Host "Starting GG-CORE with Qwen4 ($Context-token context). Loading verifies both model files first (about 30 s from NVMe)."
        Write-Host 'In a second window: .\scripts\gg.ps1 ready --wait, then .\scripts\gg.ps1 chat. Press Ctrl+C here to stop.'
        if ($LogFile) {
            # Let cmd.exe append to the new log. A PowerShell pipeline would stop reading
            # on Ctrl+C while the daemon is still draining, and its shutdown record was lost.
            & $env:ComSpec /d /c ".\gg-core-cli.exe $($serveArgs -join ' ') >> `"%GG_CORE_DEV_LOG%`" 2>&1"
        }
        else { & .\gg-core-cli.exe @serveArgs }
        $code = $LASTEXITCODE
        $finished = $true
    } finally { Pop-Location }
} finally {
    if ($held) { $guard.ReleaseMutex() }
    $guard.Dispose()
    foreach ($key in $previous.Keys) { [Environment]::SetEnvironmentVariable($key, $previous[$key]) }
    # Remove only the value this launcher supplied; an operator value was never touched.
    if ($ompOrigin -eq 'launcher') { [Environment]::SetEnvironmentVariable('OMP_WAIT_POLICY', $null) }
    if ($null -ne $writer) { $writer.Dispose() }
    # Ctrl+C stops this script as well as the daemon. Report the daemon's own result,
    # not PowerShell's interruption, once it has finished draining.
    if ($launched -and -not $finished) { Complete-GgInterrupted ([int]$global:LASTEXITCODE) }
}
Write-GgStopResult $code
exit $code
