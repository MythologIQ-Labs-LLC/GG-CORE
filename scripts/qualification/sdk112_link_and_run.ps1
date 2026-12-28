# Link and execute against one extracted archive; no model or installation service.
param([Parameter(Mandatory)][string]$Package, [Parameter(Mandatory)][string]$Work)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$pkg = (Resolve-Path $Package).Path
New-Item -ItemType Directory -Path $Work | Out-Null
$workDir = (Resolve-Path $Work).Path
$src = Join-Path $workDir 'sdk112_c_consumer.c'
$symbols = Join-Path $workDir 'sdk112_symbols.inc'
Copy-Item (Join-Path $PSScriptRoot 'sdk112_c_consumer.c') $src
$helper = Join-Path $PSScriptRoot 'sdk112_harness.py'
$header = Join-Path $pkg 'gg_core.h'
python $helper symbols $header $symbols
if ($LASTEXITCODE -ne 0) { throw 'generate C public references failed' }
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs -or $LASTEXITCODE -ne 0) { throw 'x64 MSVC toolchain unavailable' }
$devcmd = Join-Path $vs 'Common7/Tools/VsDevCmd.bat'
$exe = Join-Path $pkg 'sdk112_consumer.exe'
$dump = Join-Path $workDir 'imports.txt'
$lib = Join-Path $pkg 'gg_core.dll.lib'
$batch = Join-Path $workDir 'link.cmd'
@"
@echo off
call "$devcmd" -arch=x64 -host_arch=x64
if errorlevel 1 exit /b 1
cd /d "$workDir"
cl.exe /nologo /TC /std:c11 /W3 /Od /I"$pkg" "$src" /link /OUT:"$exe" "$lib"
if errorlevel 1 exit /b 1
dumpbin.exe /imports "$exe" > "$dump"
if errorlevel 1 exit /b 1
"@ | Set-Content -LiteralPath $batch -Encoding ascii
& cmd.exe /d /c $batch
if ($LASTEXITCODE -ne 0) { throw 'external C consumer compile/link failed' }
python $helper verify-imports $header $dump
if ($LASTEXITCODE -ne 0) { throw 'external C consumer import check failed' }
$base = Join-Path $workDir 'model-free'
New-Item -ItemType Directory -Path $base | Out-Null
Push-Location $base
try {
    & $exe $base
    if ($LASTEXITCODE -ne 0) { throw 'external C consumer runtime failed' }
} finally { Pop-Location }
