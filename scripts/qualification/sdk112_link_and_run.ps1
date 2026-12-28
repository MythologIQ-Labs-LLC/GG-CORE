# Link and execute against one extracted archive; no model or installation service.
param([Parameter(Mandatory)][string]$Package, [Parameter(Mandatory)][string]$Work,
      [Parameter(Mandatory)][string]$HistoricalHeader, [Parameter(Mandatory)][string]$IdentityDocument)
$ErrorActionPreference = 'Stop'
$pkg = (Resolve-Path -LiteralPath $Package).Path
$history = (Resolve-Path -LiteralPath $HistoricalHeader).Path
$identity = (Resolve-Path -LiteralPath $IdentityDocument).Path
New-Item -ItemType Directory -Path $Work | Out-Null
$workDir = (Resolve-Path -LiteralPath $Work).Path
$legacy = Join-Path $workDir 'legacy'
New-Item -ItemType Directory -Path $legacy | Out-Null
Copy-Item -LiteralPath $history -Destination (Join-Path $legacy 'gg_core.h')
$legacyHeader = Join-Path $legacy 'gg_core.h'
$helper = Join-Path $PSScriptRoot 'sdk112_harness.py'
$header = Join-Path $pkg 'gg_core.h'
foreach ($entry in @(@{header=$legacyHeader; work=$legacy}, @{header=$header; work=$workDir})) {
    Copy-Item (Join-Path $PSScriptRoot 'sdk112_c_consumer.c') (Join-Path $entry.work 'sdk112_c_consumer.c')
    python $helper symbols $entry.header (Join-Path $entry.work 'sdk112_symbols.inc')
    if ($LASTEXITCODE -ne 0) { throw 'generate C public references failed' }
}
$identitySrc = Join-Path $workDir 'sdk112_c_identity_consumer.c'
Copy-Item (Join-Path $PSScriptRoot 'sdk112_c_identity_consumer.c') $identitySrc
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs -or $LASTEXITCODE -ne 0) { throw 'x64 MSVC toolchain unavailable' }
$devcmd = Join-Path $vs 'Common7/Tools/VsDevCmd.bat'
$exe = Join-Path $pkg 'sdk112_consumer.exe'
$legacyExe = Join-Path $pkg 'sdk112_legacy_consumer.exe'
$identityExe = Join-Path $pkg 'sdk112_identity_consumer.exe'
$dump = Join-Path $workDir 'imports.txt'
$oldDump = Join-Path $workDir 'legacy-imports.txt'
$exports = Join-Path $workDir 'exports.txt'
$lib = Join-Path $pkg 'gg_core.dll.lib'
$dll = Join-Path $pkg 'gg_core.dll'
$batch = Join-Path $workDir 'link.cmd'
@"
@echo off
call "$devcmd" -arch=x64 -host_arch=x64
if errorlevel 1 exit /b 1
cd /d "$workDir"
cl.exe /nologo /TC /std:c11 /W3 /Od /I"$pkg" "$workDir/sdk112_c_consumer.c" /link /OUT:"$exe" "$lib"
if errorlevel 1 exit /b 1
dumpbin.exe /imports "$exe" > "$dump"
if errorlevel 1 exit /b 1
cl.exe /nologo /TC /std:c11 /W3 /Od /I"$legacy" "$legacy/sdk112_c_consumer.c" /link /OUT:"$legacyExe" "$lib"
if errorlevel 1 exit /b 1
dumpbin.exe /imports "$legacyExe" > "$oldDump"
if errorlevel 1 exit /b 1
cl.exe /nologo /TC /std:c11 /W3 /Od /I"$pkg" "$identitySrc" /link /OUT:"$identityExe" "$lib"
if errorlevel 1 exit /b 1
dumpbin.exe /exports "$dll" > "$exports"
if errorlevel 1 exit /b 1
"@ | Set-Content -LiteralPath $batch -Encoding ascii
& cmd.exe /d /c $batch
if ($LASTEXITCODE -ne 0) { throw 'external C consumer compile/link failed' }
python $helper verify-imports $header $dump
if ($LASTEXITCODE -ne 0) { throw 'external successor consumer import check failed' }
python $helper verify-imports $legacyHeader $oldDump
if ($LASTEXITCODE -ne 0) { throw 'external legacy consumer import check failed' }
python $helper verify-exports $header $exports
if ($LASTEXITCODE -ne 0) { throw 'loaded producer DLL export check failed' }
foreach ($consumer in @($exe, $legacyExe)) {
    $base = Join-Path $workDir ([System.IO.Path]::GetFileNameWithoutExtension($consumer) + '-model-free')
    New-Item -ItemType Directory -Path $base | Out-Null
    Push-Location $base
    try {
        & $consumer $base
        if ($LASTEXITCODE -ne 0) { throw 'external C consumer runtime failed' }
    } finally { Pop-Location }
}
& $identityExe $identity
if ($LASTEXITCODE -ne 0) { throw 'external C producer identity failed' }
$wrong = Join-Path $workDir 'wrong-identity.json'
$text = [System.IO.File]::ReadAllText($identity)
if (!$text.Contains('"name":"GG-CORE"')) { throw 'unexpected canonical identity bytes' }
[System.IO.File]::WriteAllText($wrong, $text.Replace('"name":"GG-CORE"', '"name":"WRONG"'), [System.Text.UTF8Encoding]::new($false))
# Exit 2 is the dedicated identity mismatch sentinel, not an unrelated launch/refusal.
# Disable automatic native error promotion only around this deliberate negative.
$previous = $PSNativeCommandUseErrorActionPreference
try {
    $PSNativeCommandUseErrorActionPreference = $false
    & $identityExe $wrong
    if ($LASTEXITCODE -ne 2) { throw 'wrong producer identity was not specifically refused' }
} finally { $PSNativeCommandUseErrorActionPreference = $previous }
& $identityExe $identity
if ($LASTEXITCODE -ne 0) { throw 'external C producer identity recovery failed' }
