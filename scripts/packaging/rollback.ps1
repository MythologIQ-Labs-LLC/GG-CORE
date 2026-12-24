#Requires -Version 5.1
<#
.SYNOPSIS
  Roll GG-CORE back to an earlier installed, verified version (Windows).
.DESCRIPTION
  Without -To, the target is the version named by <Prefix>\gg-core\previous.txt.
  The target's SHA256SUMS and manifest are re-verified (and, for a
  release-labelled target, its Authenticode signer) before anything changes.
  A missing, corrupt or foreign target is refused and current.txt is left
  untouched. The data directory (models\, tokenizers\, state\) is never read
  or modified: the switch journal stays exactly as the daemon left it.
  -Restart restarts an already-registered service named -ServiceName;
  otherwise the consuming host must restart gg-core-cli.exe itself.
#>
[CmdletBinding()]
param(
  [string]$Prefix = $env:ProgramFiles,
  [string]$To = '',
  [ValidatePattern('^[A-Za-z0-9_-]{1,64}$')][string]$ServiceName = 'gg-core',
  [switch]$AllowUnsignedRelease,
  [switch]$Restart
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lib\GgCorePackaging.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'lib\GgCoreInstall.psm1') -Force

function Select-Target([string]$Root) {
  $current = Get-GgPointer $Root 'current'
  if (-not $current) { throw "no valid current version under $Root" }
  $target = $To
  if (-not $target) { $target = Get-GgPointer $Root 'previous' }
  if (-not $target) { throw 'no rollback target: pass -To VERSION (no previous version recorded)' }
  if (-not (Test-GgVersion $target)) { throw "invalid target version: $target" }
  if ($target -ceq $current) { throw "target $target is already current" }
  if (-not (Test-Path -LiteralPath (Join-Path $Root $target) -PathType Container)) {
    throw "target version $target is not installed under $Root"
  }
  @{ Current = $current; Target = $target }
}

function Assert-Target([string]$Dir, [string]$Target, [string]$Current) {
  try { $m = Test-GgPackage -Directory $Dir }
  catch { throw "target $Target failed verification ($_); current stays $Current" }
  if ($m.version -cne $Target) { throw "target directory $Target holds version $($m.version); refused" }
  if ($m.target -cne (Get-GgHostTarget)) { throw "target $Target is for $($m.target), not this host" }
  if (-not (Test-Path -LiteralPath (Join-Path $Dir 'gg-core-cli.exe') -PathType Leaf)) { throw "target $Target has no gg-core-cli.exe" }
  if ($m.label -cne 'release') { return }
  $problems = Get-GgReleaseSignatureProblem $Dir
  if ($problems.Count -eq 0 -and $m.authenticode -ceq 'verified') { return }
  if (-not $AllowUnsignedRelease) { throw "target $Target is release-labelled but not verifiably signed: $($problems -join '; ')" }
  Write-Warning "rolling back to an UNSIGNED release-labelled version (-AllowUnsignedRelease)"
}

$root = Join-Path $Prefix 'gg-core'
$sel = Select-Target $root
Assert-Target -Dir (Join-Path $root $sel.Target) -Target $sel.Target -Current $sel.Current
Set-GgPointer $root 'current' $sel.Target
Set-GgPointer $root 'previous' $sel.Current
Write-Output "rolled back: current -> $($sel.Target) (previous -> $($sel.Current)); state directory untouched"
if ($Restart) {
  if (-not (Get-Service -Name $ServiceName -ErrorAction SilentlyContinue)) { throw "service '$ServiceName' is not registered; restart the consuming host instead" }
  Restart-Service -Name $ServiceName
  Write-Output "service '$ServiceName' restarted"
} else {
  Write-Output "restart gg-core-cli.exe (or its supervising host) to run $($sel.Target)"
}
