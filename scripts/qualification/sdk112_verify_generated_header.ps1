# Use the same installed x64 MSVC environment as the external consumer.
param([Parameter(Mandatory)][string]$Header, [Parameter(Mandatory)][string]$Work)
$ErrorActionPreference = 'Stop'
$headerPath = (Resolve-Path -LiteralPath $Header -ErrorAction Stop).Path
$gate = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot 'sdk112_c_identity_gate.py')).Path
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$vs = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
if (!$vs -or $LASTEXITCODE -ne 0) { throw 'x64 MSVC toolchain unavailable' }
$devcmd = Join-Path $vs 'Common7/Tools/VsDevCmd.bat'
New-Item -ItemType Directory -Path $Work | Out-Null
$batch = Join-Path (Resolve-Path -LiteralPath $Work).Path 'header-gate.cmd'
@"
@echo off
call "$devcmd" -arch=x64 -host_arch=x64
if errorlevel 1 exit /b 1
python "$gate" header "$headerPath" --cc cl --cxx cl
if errorlevel 1 exit /b 1
"@ | Set-Content -LiteralPath $batch -Encoding ascii
& cmd.exe /d /c $batch
if ($LASTEXITCODE -ne 0) { throw 'native-generated header shape or C/C++ collision gate failed' }
