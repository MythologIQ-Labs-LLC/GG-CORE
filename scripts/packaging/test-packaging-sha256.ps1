#Requires -Version 5.1
# Internal native fixture. Hash actual bytes through the package helper.
param(
  [Parameter(Mandatory)][string]$Path,
  [string]$BaseDirectory,
  [switch]$ExclusiveDuring,
  [switch]$VerifyExclusiveAfter
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lib/GgCorePackaging.psm1') -Force
$lock = $null
$pushed = $false
try {
  if ($BaseDirectory) {
    Push-Location -LiteralPath $BaseDirectory
    $pushed = $true
  }
  if ($ExclusiveDuring) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    $lock = [System.IO.File]::Open($item.FullName, [System.IO.FileMode]::Open,
      [System.IO.FileAccess]::Read, [System.IO.FileShare]::None)
  }
  $digest = Get-GgSha256 $Path
  if ($VerifyExclusiveAfter) {
    $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
    $probe = [System.IO.File]::Open($item.FullName, [System.IO.FileMode]::Open,
      [System.IO.FileAccess]::Read, [System.IO.FileShare]::None)
    $probe.Dispose()
  }
  Write-Output $digest
} finally {
  if ($null -ne $lock) { $lock.Dispose() }
  if ($pushed) { Pop-Location }
}
