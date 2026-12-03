#Requires -Version 5.1
<#
.SYNOPSIS
  Install a verified GG-CORE offline package on Windows into
  <Prefix>\gg-core\<version>\ and atomically repoint current.txt.
.DESCRIPTION
  Verifies SHA256SUMS and the package manifest (optionally pinned with
  -ManifestSha256 from a trusted channel), refuses a foreign target, and for
  a release-labelled package re-checks the 'MythologIQ Labs, LLC'
  Authenticode signature. Installs into a new version directory (never
  overwrites one), prepares the data directory (models\, tokenizers\, and
  an owner-only state\ for the switch journal), writes <root>\bin\gg-core-cli.cmd
  and renders a service registration TEMPLATE that is never executed.
  Nothing is downloaded. No service is registered; -Start only starts a
  service the operator already registered under -ServiceName.
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory)][string]$Package,
  [string]$Prefix = $env:ProgramFiles,
  [string]$DataDir = (Join-Path $env:ProgramData 'gg-core'),
  [string]$ServiceAccount = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name,
  [ValidatePattern('^[A-Za-z0-9_-]{1,64}$')][string]$ServiceName = 'gg-core',
  [string]$ManifestSha256 = '',
  [switch]$AllowUnsignedRelease,
  [switch]$NoExecCheck,
  [switch]$Start
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lib\GgCorePackaging.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'lib\GgCoreInstall.psm1') -Force
$Names = Get-GgPackageNames
$script:Work = $null

function Open-Package {
  $item = Get-Item -LiteralPath $Package -Force
  if ($item -is [System.IO.DirectoryInfo]) { return $item.FullName }
  $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
  $listing = @(& $tar -tzf $item.FullName)
  if ($LASTEXITCODE -ne 0) { throw 'cannot list package archive' }
  foreach ($entry in $listing) {
    if ($entry -match '^([\\/]|[A-Za-z]:)' -or $entry -match '(^|[\\/])\.\.([\\/]|$)') { throw "archive contains unsafe path: $entry" }
  }
  $script:Work = Join-Path ([System.IO.Path]::GetTempPath()) ("gg-core-install-" + [guid]::NewGuid())
  New-Item -ItemType Directory -Path $script:Work | Out-Null
  & $tar -xzf $item.FullName -C $script:Work
  if ($LASTEXITCODE -ne 0) { throw 'archive extraction failed' }
  $roots = @(Get-ChildItem -LiteralPath $script:Work -Force)
  if ($roots.Count -ne 1 -or -not $roots[0].PSIsContainer) { throw 'archive must contain exactly one package directory' }
  $roots[0].FullName
}

function Assert-Source([string]$Dir) {
  $m = Test-GgPackage -Directory $Dir -ManifestSha256 $ManifestSha256
  if ($m.target -cne (Get-GgHostTarget)) { throw "package target $($m.target) does not match this host ($(Get-GgHostTarget))" }
  if (-not (Test-Path -LiteralPath (Join-Path $Dir 'gg-core-cli.exe') -PathType Leaf)) { throw 'package has no gg-core-cli.exe' }
  if ($m.label -ceq 'release') { Assert-ReleaseSignature -Dir $Dir -Manifest $m }
  $m
}

function Assert-ReleaseSignature([string]$Dir, $Manifest) {
  $problems = Get-GgReleaseSignatureProblem $Dir
  if ($Manifest.authenticode -ceq 'verified' -and $problems.Count -eq 0) { return }
  $why = "authenticode=$($Manifest.authenticode); " + ($problems -join '; ')
  if (-not $AllowUnsignedRelease) { throw "release package refused: not verifiably signed by 'MythologIQ Labs, LLC' ($why)" }
  Write-Warning "installing an UNSIGNED release-labelled package (-AllowUnsignedRelease): $why"
}

function Install-Version([string]$Source, [string]$Root, [string]$Version) {
  $dest = Join-Path $Root $Version
  New-Item -ItemType Directory -Force -Path $Root | Out-Null
  if (Test-Path -LiteralPath $dest) {
    $same = (Get-GgSha256 (Join-Path $dest $Names.Manifest)) -ceq (Get-GgSha256 (Join-Path $Source $Names.Manifest))
    if (-not $same) { throw "$dest exists with different content; refusing to overwrite" }
    Test-GgPackage -Directory $dest | Out-Null
    Write-Host "version $Version already installed and verified"
    return $dest
  }
  $incoming = Join-Path $Root ".incoming.$Version.$PID"
  Copy-Item -LiteralPath $Source -Destination $incoming -Recurse
  try { Test-GgPackage -Directory $incoming -ManifestSha256 $ManifestSha256 | Out-Null }
  catch { Remove-Item -LiteralPath $incoming -Recurse -Force; throw "copied package failed verification: $_" }
  Move-Item -LiteralPath $incoming -Destination $dest
  $dest
}

function Assert-Binary([string]$Dest, $Manifest) {
  if ($NoExecCheck) { Write-Warning 'skipping binary execution check (-NoExecCheck)'; return }
  $out = (& (Join-Path $Dest 'gg-core-cli.exe') version --json) -join ''
  if ($LASTEXITCODE -ne 0) { throw 'installed binary failed to run' }
  $doc = $out | ConvertFrom-Json
  if ($doc.version -cne $Manifest.version -or $doc.commit -cne $Manifest.commit) {
    throw 'installed binary reports a different version or commit than its manifest'
  }
}

function Initialize-DataDir {
  foreach ($sub in @('models', 'tokenizers', 'state')) {
    New-Item -ItemType Directory -Force -Path (Join-Path $DataDir $sub) | Out-Null
  }
  $current = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name
  $rights = 'ReadAndExecute'
  if ($ServiceAccount -ieq $current) { $rights = 'FullControl' }
  Set-GgDataAcl -DataDir $DataDir -Account $ServiceAccount -AccountRights $rights
  Write-Host "data dir $DataDir prepared; state\ grants only $ServiceAccount (protected DACL)"
}

function Write-ServiceTemplate([string]$Root, [string]$Dest) {
  $dir = Join-Path $Root 'service'
  New-Item -ItemType Directory -Force -Path $dir | Out-Null
  $text = [System.IO.File]::ReadAllText((Join-Path $Dest 'templates\windows-service.txt.in'))
  $text = $text.Replace('@INSTALL_ROOT@', $Root).Replace('@DATA_DIR@', $DataDir)
  $text = $text.Replace('@SERVICE_NAME@', $ServiceName).Replace('@SERVICE_ACCOUNT@', $ServiceAccount)
  Write-GgTextFile (Join-Path $dir 'register-service.txt') $text
  Write-Host "service registration template (not executed): $(Join-Path $dir 'register-service.txt')"
}

function Switch-Current([string]$Root, [string]$Version) {
  $old = Get-GgPointer $Root 'current'
  if ($old -ceq $Version) { Write-Host "current already $Version"; return }
  Set-GgPointer $Root 'current' $Version
  if ($old) { Set-GgPointer $Root 'previous' $old }
  Write-Host "current -> $Version$(if ($old) { " (previous -> $old)" })"
}

function Start-RegisteredService {
  $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
  if (-not $svc) { throw "service '$ServiceName' is not registered; see service\register-service.txt (nothing was started)" }
  if ($svc.Status -eq 'Running') { Restart-Service -Name $ServiceName } else { Start-Service -Name $ServiceName }
  Write-Host "service '$ServiceName' started"
}

try {
  if ($ManifestSha256 -and -not (Test-GgHex64 $ManifestSha256)) { throw '-ManifestSha256 must be 64 lowercase hex' }
  Resolve-GgAccount $ServiceAccount | Out-Null
  $source = Open-Package
  $manifest = Assert-Source $source
  $root = Join-Path $Prefix 'gg-core'
  $dest = Install-Version -Source $source -Root $root -Version $manifest.version
  Assert-Binary -Dest $dest -Manifest $manifest
  Initialize-DataDir
  Write-GgLauncher $root
  Write-ServiceTemplate -Root $root -Dest $dest
  Switch-Current -Root $root -Version $manifest.version
  if ($Start) { Start-RegisteredService }
  Write-Output "installed GG-CORE $($manifest.version) at $dest"
} finally {
  if ($script:Work) { Remove-Item -LiteralPath $script:Work -Recurse -Force -ErrorAction SilentlyContinue }
}
