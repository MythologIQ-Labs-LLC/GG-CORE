#Requires -Version 5.1
<#
.SYNOPSIS
  Assemble a versioned, offline GG-CORE package from an already-built
  Windows release directory. Never downloads, builds or signs anything.
.DESCRIPTION
  Produces <OutDir>\gg-core-v<ver>-<target>-offline\ (binaries, LICENSE,
  docs subset, tools, templates, gg-core-package.json, SHA256SUMS) and a
  deterministic .tar.gz (System32 tar.exe, sorted list, fixed mtime/owner,
  ustar, no gzip timestamp) with a .sha256 file.

  A release-labelled package requires the gguf feature, a full 40-character commit hash, the
  verified app-local MSVC runtime and a valid Authenticode signature by
  'MythologIQ Labs, LLC' on gg-core-cli.exe and gg_core.dll. Signing itself
  follows the company Windows code-signing standard and is not done here.
  An ffi build also requires gg_core.dll, gg_core.dll.lib and gg_core.h.
  -Unsigned permits an unsigned release-labelled package for development
  only; the manifest then records authenticode = "unsigned-override".
.EXAMPLE
  .\build-release-package.ps1 -ReleaseDir ..\..\core-runtime\target\release -OutDir C:\pkg -Label release
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory)][string]$ReleaseDir,
  [Parameter(Mandatory)][string]$OutDir,
  [ValidateSet('dev', 'release')][string]$Label = 'dev',
  [string]$VersionJson = '',
  [string]$Header = '',
  [long]$SourceDateEpoch = -1,
  [switch]$Unsigned
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lib\GgCorePackaging.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'lib\GgCoreInstall.psm1') -Force

$RepoRoot = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$Release = (Resolve-Path -LiteralPath $ReleaseDir).Path
$Names = Get-GgPackageNames
$RuntimeFiles = @('msvcp140.dll', 'vcomp140.dll', 'vcruntime140.dll', 'vcruntime140_1.dll', 'MSVC_REDISTRIBUTABLES.json')
# NVIDIA CUDA Toolkit 12.9 runtime, carried only by a CUDA build. NVIDIA ships these files without an
# Authenticode signature, so each is pinned by the SHA-256 it has in the NVIDIA-signed 12.9 installer.
$CudaFiles = [ordered]@{
  'cudart64_12.dll' = '760c38928bbe5759f7b31ed6692599eb7ec83cedd5702e84c2b72028a89837e1'
  'cublas64_12.dll' = '90052a83efd1b57a8e3616a6590b335855f81b814a4f16eecb7b5bf6d1b1d4eb'
  'cublasLt64_12.dll' = 'c3a05ea244c937314afec09f87b91f814c7e27977681f6c67eb51bb06ced3a4a'
}
$Docs = [ordered]@{
  'docs\RELEASE_SUPPORT_AND_MAINTENANCE.md'      = 'docs/RELEASE_SUPPORT_AND_MAINTENANCE.md'
  'docs\operations\OFFLINE_INSTALL_AND_ROLLBACK.md' = 'docs/OFFLINE_INSTALL_AND_ROLLBACK.md'
  'SECURITY.md'                                  = 'docs/SECURITY.md'
  'CHANGELOG.md'                                 = 'docs/CHANGELOG.md'
}
$Tools = @('install-offline.ps1', 'rollback.ps1', 'recover-state.ps1', 'lib/GgCorePackaging.psm1', 'lib/GgCoreInstall.psm1')

function Read-Identity {
  $exe = Join-Path $Release 'gg-core-cli.exe'
  if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) { throw "gg-core-cli.exe missing from $Release" }
  if ($VersionJson) { $doc = [System.IO.File]::ReadAllText($VersionJson) } else { $doc = (& $exe version --json) -join '' }
  $id = $doc | ConvertFrom-Json
  if ($id.name -cne 'GG-CORE') { throw 'version JSON is not a GG-CORE document' }
  if (-not (Test-GgVersion $id.version)) { throw "invalid version: $($id.version)" }
  if ($id.target -cnotmatch '^windows-[a-z0-9_]+$') { throw "this builder packages windows targets only (got: $($id.target))" }
  foreach ($f in @($id.features)) { if ($f -cnotmatch '^[a-z0-9-]+$') { throw "malformed feature: $f" } }
  $sde = $SourceDateEpoch
  if ($sde -lt 0) { $sde = 0; if ($env:SOURCE_DATE_EPOCH) { $sde = [long]$env:SOURCE_DATE_EPOCH } }
  $arch = $id.PSObject.Properties['cuda_architectures']
  [pscustomobject]@{
    cuda = ($null -ne $arch -and $arch.Value -is [string] -and $arch.Value -cne 'not-compiled')
    version = $id.version; commit = $id.commit; target = $id.target; features = @($id.features)
    label = $Label; authenticode = 'not-checked'; source_date_epoch = $sde
  }
}

function Assert-ReleaseLabel($Identity) {
  if ($Label -ne 'release') { return }
  if (@($Identity.features) -notcontains 'gguf') { throw 'release package refused: binary lacks the gguf feature' }
  if ($Identity.commit -isnot [string] -or $Identity.commit -cnotmatch '\A[0-9a-f]{40}\z') { throw "release package refused: commit must be a full 40-character lowercase Git hash ($($Identity.commit))" }
  foreach ($name in $RuntimeFiles) {
    if (-not (Test-Path -LiteralPath (Join-Path $Release $name) -PathType Leaf)) { throw "release package refused: $name missing" }
  }
  & (Join-Path $RepoRoot 'scripts\verify-windows-msvc-runtime.ps1') -StageDirectory $Release
  $problems = Get-GgReleaseSignatureProblem $Release
  if ($problems.Count -eq 0) { $Identity.authenticode = 'verified'; return }
  if (-not $Unsigned) {
    throw ("release package refused, binaries not signed by 'MythologIQ Labs, LLC': " + ($problems -join '; ') +
      '. Sign per the company Windows code-signing standard, or pass -Unsigned for a development build.')
  }
  Write-Warning ('UNSIGNED release-labelled package (-Unsigned): ' + ($problems -join '; '))
  $Identity.authenticode = 'unsigned-override'
}

function Copy-Staged([string]$Source, [string]$Rel) {
  if (-not (Test-Path -LiteralPath $Source -PathType Leaf)) { throw "required file missing: $Source" }
  $dest = Join-Path $script:Stage ($Rel.Replace('/', '\'))
  New-Item -ItemType Directory -Force -Path (Split-Path -Parent $dest) | Out-Null
  Copy-Item -LiteralPath $Source -Destination $dest
}

function Copy-Optional([string]$Source, [string]$Rel) {
  if (Test-Path -LiteralPath $Source -PathType Leaf) { Copy-Staged $Source $Rel }
}

# A CUDA build cannot start without these three DLLs, so the package carries them or is refused.
# Only the pinned, unmodified NVIDIA files are accepted.
function Copy-CudaRuntime {
  foreach ($name in $CudaFiles.Keys) {
    $source = Join-Path $Release $name
    if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "CUDA package refused: $name missing from $Release" }
    if ((Get-GgSha256 $source) -cne $CudaFiles[$name]) { throw "CUDA package refused: $name is not the pinned CUDA 12.9 file" }
    Copy-Staged $source $name
  }
  Copy-Staged (Join-Path $PSScriptRoot 'templates\NVIDIA_CUDA_RUNTIME_NOTICE.txt') 'NVIDIA_CUDA_RUNTIME_NOTICE.txt'
}

# An ffi build must supply the actual linker-produced import library, DLL
# and generated header together. CLI-only packages retain their existing
# optional header/DLL behavior; do not attach a possibly stale .lib.
function Assert-CsdkInputs {
  if (@($identity.features) -notcontains 'ffi') { return }
  $h = $Header
  if (-not $h) { $h = Join-Path $Release 'gg_core.h' }
  $library = Join-Path $Release 'gg_core.dll.lib'
  foreach ($path in @((Join-Path $Release 'gg_core.dll'), $h, $library)) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf) -or
        (Get-Item -LiteralPath $path).Length -eq 0) {
      throw "C SDK package refused: required nonempty file missing: $path"
    }
    if ((Get-Item -LiteralPath $path -Force).Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
      throw "C SDK package refused: reparse point: $path"
    }
  }
  # Validate COFF archive framing here without adding a Python/toolchain
  # dependency to the offline builder. Consumer link testing remains separate.
  $stream = [System.IO.File]::OpenRead($library)
  try {
    $magic = New-Object byte[] 8
    $read = $stream.Read($magic, 0, 8)
    if ($read -ne 8 -or $stream.Length -le 8 -or [System.Text.Encoding]::ASCII.GetString($magic) -cne "!<arch>`n") {
      throw 'C SDK package refused: invalid COFF import archive'
    }
  } finally { $stream.Dispose() }
}

function Copy-PackageContent {
  Copy-Staged (Join-Path $Release 'gg-core-cli.exe') 'gg-core-cli.exe'
  $h = $Header
  if (-not $h) { $h = Join-Path $Release 'gg_core.h' }
  if (@($identity.features) -contains 'ffi') {
    Copy-Staged (Join-Path $Release 'gg_core.dll') 'gg_core.dll'
    Copy-Staged (Join-Path $Release 'gg_core.dll.lib') 'gg_core.dll.lib'
    Copy-Staged $h 'gg_core.h'
  } else {
    Copy-Optional (Join-Path $Release 'gg_core.dll') 'gg_core.dll'
    Copy-Optional $h 'gg_core.h'
  }
  foreach ($name in $RuntimeFiles) { Copy-Optional (Join-Path $Release $name) $name }
  if ($identity.cuda) { Copy-CudaRuntime }
  Copy-Staged (Join-Path $RepoRoot 'LICENSE') 'LICENSE'
  Copy-Staged (Join-Path $RepoRoot 'README.md') 'README.md'
  $notice = Join-Path $RepoRoot 'NOTICE'
  if (@($identity.features) -contains 'gguf') { Copy-Staged $notice 'NOTICE' }
  else { Copy-Optional $notice 'NOTICE' }
  foreach ($k in $Docs.Keys) { Copy-Staged (Join-Path $RepoRoot $k) $Docs[$k] }
  foreach ($t in $Tools) { Copy-Staged (Join-Path $PSScriptRoot $t.Replace('/', '\')) "tools/$t" }
  Copy-Staged (Join-Path $PSScriptRoot 'templates\windows-service.txt.in') 'templates/windows-service.txt.in'
}

function Write-ManifestAndSums($Identity) {
  $files = Get-GgPackageFile $script:Stage
  $manifestText = Format-GgManifest -Identity $Identity -Directory $script:Stage -Files $files
  Write-GgTextFile (Join-Path $script:Stage $Names.Manifest) $manifestText
  $files = Get-GgPackageFile $script:Stage
  Write-GgTextFile (Join-Path $script:Stage $Names.Sums) (Format-GgSums -Directory $script:Stage -Files $files)
}

function Write-Archive([long]$Epoch) {
  $name = Split-Path -Leaf $script:Stage
  $time = [DateTimeOffset]::FromUnixTimeSeconds($Epoch).UtcDateTime
  Get-ChildItem -LiteralPath $script:Stage -Recurse -Force | ForEach-Object { $_.LastWriteTimeUtc = $time }
  (Get-Item -LiteralPath $script:Stage).LastWriteTimeUtc = $time
  $list = Join-Path $script:Out ".$name.list"
  $entries = (Get-GgPackageFile $script:Stage) | ForEach-Object { "$name/$_" }
  Write-GgTextFile $list (($entries -join "`n") + "`n")
  $archive = Join-Path $script:Out "$name.tar.gz"
  $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
  & $tar -c -z --format ustar --options 'gzip:!timestamp' --uid 0 --gid 0 --uname root --gname root `
    -f $archive -C $script:Out -T $list
  if ($LASTEXITCODE -ne 0) { throw 'tar.exe failed to write the archive' }
  $archivedEntries = @(& $tar -t -z -f $archive)
  if ($LASTEXITCODE -ne 0 -or ($archivedEntries -join "`n") -cne ($entries -join "`n")) {
    throw 'tar.exe archive contents differ from the staged file list'
  }
  # For an ffi package, validate bytes after archive round-trip using the
  # original stage's manifest pin. The installer retains its independent
  # verification, and no new host tool is needed.
  if (@($identity.features) -contains 'ffi') {
    $inspect = Join-Path $script:Out ('.inspect-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $inspect | Out-Null
    try {
      & $tar -x -z -f $archive -C $inspect
      if ($LASTEXITCODE -ne 0) { throw 'tar.exe failed to verify archive round-trip' }
      $pin = Get-GgSha256 (Join-Path $script:Stage $Names.Manifest)
      Test-GgPackage -Directory (Join-Path $inspect $name) -ManifestSha256 $pin | Out-Null
    } finally { Remove-Item -LiteralPath $inspect -Recurse -Force }
  }
  Remove-Item -LiteralPath $list
  Write-GgTextFile "$archive.sha256" "$(Get-GgSha256 $archive)  $name.tar.gz`n"
  $archive
}

$identity = Read-Identity
Assert-ReleaseLabel $identity
Assert-CsdkInputs
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$script:Out = (Resolve-Path -LiteralPath $OutDir).Path
$script:Stage = Join-Path $script:Out "gg-core-v$($identity.version)-$($identity.target)-offline"
if (Test-Path -LiteralPath $script:Stage) { throw "refusing to overwrite existing package: $script:Stage" }
New-Item -ItemType Directory -Path $script:Stage | Out-Null
Copy-PackageContent
Write-ManifestAndSums $identity
Test-GgPackage -Directory $script:Stage | Out-Null
$archive = Write-Archive $identity.source_date_epoch
Write-Output "package: $script:Stage"
Write-Output "archive: $archive"
Write-Output "manifest sha256: $(Get-GgSha256 (Join-Path $script:Stage $Names.Manifest))"
