#Requires -Version 5.1
# SDK112 development-only verifier, never a substitute for the strict release
# verifier. Keep its signed runtime manifest checks synchronized with the
# release verifier; the source guard compares their complete common block.
[CmdletBinding()]
param(
  [Parameter(Mandatory)][string]$StageDirectory,
  [Parameter(Mandatory)][ValidatePattern('^[0-9a-f]{40}$')][string]$ExpectedCommit
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot '../windows-microsoft-signature.ps1')
Import-Module (Join-Path $PSScriptRoot '../packaging/lib/GgCorePackaging.psm1') -Force
$stage = (Resolve-Path -LiteralPath $StageDirectory -ErrorAction Stop).Path
$manifestPath = Join-Path $stage 'MSVC_REDISTRIBUTABLES.json'
if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) {
  throw 'MSVC runtime provenance manifest missing from Windows package'
}
$manifest = Get-Content -LiteralPath $manifestPath -Raw | ConvertFrom-Json
if ($manifest.format_version -ne 1 -or $manifest.architecture -ne 'x64' -or
    $manifest.distribution -ne 'licensed-visual-studio-app-local-redist') {
  throw 'Unexpected app-local runtime manifest schema or architecture'
}
$required = @('msvcp140.dll', 'vcomp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll')
$listed = @($manifest.windows_runtime)
if ($listed.Count -ne $required.Count) { throw 'Unexpected number of Microsoft runtime entries' }
$seen = @{}
$versions = @{}
foreach ($item in $listed) {
  $name = [string]$item.file
  if ($name -notin $required -or $seen.ContainsKey($name)) {
    throw 'Unexpected or duplicate Microsoft runtime DLL entry'
  }
  $seen[$name] = $true
  $path = Join-Path $stage $name
  if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
    throw "Missing required packaged $name"
  }
  Assert-MicrosoftSigned -Path $path
  $fileVersion = (Get-Item -LiteralPath $path).VersionInfo.FileVersion
  if ([string]::IsNullOrWhiteSpace($fileVersion) -or $fileVersion -ne [string]$item.version) {
    throw "Runtime version mismatch: $name file=$fileVersion manifest=$($item.version)"
  }
  $versions[$fileVersion] = $true
  $actual = Get-GgSha256 $path
  if ($actual -ne [string]$item.sha256) {
    throw "Runtime SHA-256 mismatch: $name"
  }
}
foreach ($name in $required) {
  if (-not $seen.ContainsKey($name)) { throw "Omitted required DLL $name" }
}
if ($versions.Count -ne 1) { throw "Packaged runtime DLL versions disagree: $($versions.Keys -join ', ')" }
$runtimeVersion = [version]@($versions.Keys)[0]
if ($runtimeVersion -lt [version][string]$manifest.source_version) {
  throw "Packaged runtime $runtimeVersion is older than its declared redistributable set $($manifest.source_version)"
}
$exe = Join-Path $stage 'gg-core-cli.exe'
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw 'SDK dev package has no gg-core-cli.exe' }
$version = & $exe version --json
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($version)) {
  throw 'SDK dev CLI could not launch'
}
$meta = $version | ConvertFrom-Json
if ($meta.commit -cne $ExpectedCommit -or $meta.target -cne 'windows-x86_64' -or
    'ffi' -notin @($meta.features) -or 'gguf' -in @($meta.features)) {
  throw 'Wrong exact-source Windows ffi-only SDK dev CLI'
}
Write-Output "SDK112 DEV ONLY: signed runtime manifest/hash + exact-source ffi CLI startup; release GGUF closure NOT qualified"
