#Requires -Version 5.1
<#
.SYNOPSIS
  Operator recovery for a stopped GG-CORE daemon (Windows).
.DESCRIPTION
  Always reports whether <DataDir>\state is a real directory with a
  protected DACL granting only -ServiceAccount (what the daemon creates for
  its switch journal).
  -VerifyModels (read-only) refuses reparse points under models\ and
  tokenizers\ and checks every model that has a sibling <file>.manifest.json
  (or legacy manifest.json) against its sha256 and size_bytes.
  -ArchiveJournal -ConfirmArchive runs
  'gg-core-cli.exe models switch-journal-archive --confirm' from the data
  directory. Run it AS the daemon account with the daemon stopped (the CLI
  also refuses while the daemon holds the journal lock). History is renamed
  beside the journal, never deleted; it is a replay boundary for switch IDs.
#>
[CmdletBinding()]
param(
  [string]$Prefix = $env:ProgramFiles,
  [string]$DataDir = (Join-Path $env:ProgramData 'gg-core'),
  [string]$ServiceAccount = [System.Security.Principal.WindowsIdentity]::GetCurrent().Name,
  [ValidatePattern('^[A-Za-z0-9_-]{1,64}$')][string]$ServiceName = 'gg-core',
  [switch]$VerifyModels,
  [switch]$ArchiveJournal,
  [switch]$ConfirmArchive
)
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lib\GgCorePackaging.psm1') -Force
Import-Module (Join-Path $PSScriptRoot 'lib\GgCoreInstall.psm1') -Force
$script:Failures = 0

function Write-Problem([string]$Message) { Write-Output $Message; $script:Failures++ }

function Test-StateDir {
  $state = Join-Path $DataDir 'state'
  if (-not (Test-Path -LiteralPath $state)) { Write-Output 'state: absent (the daemon creates it owner-only on start)'; return }
  $item = Get-Item -LiteralPath $state -Force
  if (-not $item.PSIsContainer -or ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {
    Write-Problem "state: NOT a real directory: $state"; return
  }
  if ($PSVersionTable.PSVersion.Major -ge 6) {
    $acl = [System.IO.FileSystemAclExtensions]::GetAccessControl($item)
  } else {
    $acl = $item.GetAccessControl()
  }
  $sid = (Resolve-GgAccount $ServiceAccount).Translate([System.Security.Principal.SecurityIdentifier])
  if (-not $acl.AreAccessRulesProtected) { Write-Problem 'state: FAIL DACL inherits from its parent (must be protected)' }
  $rules = $acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])
  foreach ($rule in $rules) {
    if ($rule.IdentityReference -ne $sid) { Write-Problem "state: FAIL extra access for $($rule.IdentityReference.Value)" }
  }
  Write-Output "state: $state checked against $ServiceAccount ($($rules.Count) rule(s))"
}

function Get-ModelManifest([System.IO.FileInfo]$File) {
  $specific = "$($File.FullName).manifest.json"
  if (Test-Path -LiteralPath $specific -PathType Leaf) { return $specific }
  $legacy = Join-Path $File.DirectoryName 'manifest.json'
  if (Test-Path -LiteralPath $legacy -PathType Leaf) { return $legacy }
  ''
}

function Test-Model([System.IO.FileInfo]$File) {
  $manifest = Get-ModelManifest $File
  if (-not $manifest) { Write-Output "model: UNVERIFIED (no manifest) $($File.FullName)"; return }
  try { $m = [System.IO.File]::ReadAllText($manifest) | ConvertFrom-Json; $want = "$($m.sha256)".ToLowerInvariant(); $size = [long]$m.size_bytes }
  catch { Write-Problem "model: FAIL unparseable manifest $manifest"; return }
  if (-not (Test-GgHex64 $want)) { Write-Problem "model: FAIL manifest sha256 malformed $manifest"; return }
  if ((Get-GgSha256 $File.FullName) -cne $want -or $File.Length -ne $size) {
    Write-Problem "model: FAIL digest/size mismatch $($File.FullName)"; return
  }
  Write-Output "model: OK $($File.FullName)"
}

function Test-ModelDir {
  foreach ($sub in @('models', 'tokenizers')) {
    $dir = Join-Path $DataDir $sub
    if (-not (Test-Path -LiteralPath $dir -PathType Container)) { Write-Output "models: missing directory $dir"; continue }
    foreach ($entry in (Get-GgTreeEntry $dir)) {
      if ($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
        Write-Problem "models: FAIL reparse point (the loader refuses it): $($entry.FullName)"
      } elseif ($sub -eq 'models' -and $entry -is [System.IO.FileInfo] -and $entry.Extension -ne '.json') {
        Test-Model $entry
      }
    }
  }
}

function Invoke-JournalArchive {
  if (-not $ConfirmArchive) { throw '-ArchiveJournal requires -ConfirmArchive (replay boundary)' }
  $svc = Get-Service -Name $ServiceName -ErrorAction SilentlyContinue
  if ($svc -and $svc.Status -ne 'Stopped') { throw "service '$ServiceName' is $($svc.Status); stop it before archiving" }
  $root = Join-Path $Prefix 'gg-core'
  $current = Get-GgPointer $root 'current'
  if (-not $current) { throw "no installed current version under $root" }
  $cli = Join-Path (Join-Path $root $current) 'gg-core-cli.exe'
  Push-Location -LiteralPath $DataDir
  try { & $cli models switch-journal-archive --confirm; $code = $LASTEXITCODE } finally { Pop-Location }
  if ($code -ne 0) { Write-Problem "switch-journal-archive refused (exit $code); is the daemon stopped and are you $ServiceAccount?" }
}

if (-not (Test-Path -LiteralPath $DataDir -PathType Container)) { throw "data directory not found: $DataDir" }
Test-StateDir
if ($VerifyModels) { Test-ModelDir }
if ($ArchiveJournal) { Invoke-JournalArchive }
if ($script:Failures -gt 0) { Write-Output "recover-state: $script:Failures problem(s) found"; exit 1 }
Write-Output 'recover-state: no problems found'
