#Requires -Version 5.1
<#
.SYNOPSIS
  Install-time helpers for GG-CORE on Windows: atomic version pointers,
  the PATH launcher, owner-only ACLs and Authenticode signer checks.
  No network access; never registers or starts a service.
#>
Set-StrictMode -Version Latest

$script:Signer = 'MythologIQ Labs, LLC'
$script:VersionRe = '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'

<#
.SYNOPSIS
  Read <Root>\<Name>.txt (a version pointer); '' when absent or invalid.
#>
function Get-GgPointer([string]$Root, [string]$Name) {
  $path = Join-Path $Root "$Name.txt"
  if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { return '' }
  $value = [System.IO.File]::ReadAllText($path).Trim()
  if ($value -cmatch $script:VersionRe) { return $value }
  ''
}

<#
.SYNOPSIS
  Atomically replace <Root>\<Name>.txt: write a temp file in the same
  directory, then ReplaceFile/MoveFile it over the pointer.
#>
function Set-GgPointer([string]$Root, [string]$Name, [string]$Version) {
  if ($Version -cnotmatch $script:VersionRe) { throw "invalid version: $Version" }
  $dest = Join-Path $Root "$Name.txt"
  $tmp = Join-Path $Root ".$Name.tmp.$PID"
  [System.IO.File]::WriteAllText($tmp, "$Version`n", (New-Object System.Text.UTF8Encoding $false))
  if (Test-Path -LiteralPath $dest -PathType Leaf) {
    [System.IO.File]::Replace($tmp, $dest, [NullString]::Value)
  } else {
    [System.IO.File]::Move($tmp, $dest)
  }
}

<#
.SYNOPSIS
  Write <Root>\bin\gg-core-cli.cmd, which runs the version named by
  current.txt. Hosts that must deliver CTRL_BREAK_EVENT should resolve
  current.txt themselves and launch gg-core-cli.exe directly.
#>
function Write-GgLauncher([string]$Root) {
  $bin = Join-Path $Root 'bin'
  New-Item -ItemType Directory -Force -Path $bin | Out-Null
  $cmd = @(
    '@echo off',
    'setlocal',
    'set /p GGCORE_VERSION=<"%~dp0..\current.txt"',
    'if not defined GGCORE_VERSION (echo gg-core: no current version 1>&2 & exit /b 1)',
    '"%~dp0..\%GGCORE_VERSION%\gg-core-cli.exe" %*',
    'exit /b %ERRORLEVEL%'
  ) -join "`r`n"
  [System.IO.File]::WriteAllText((Join-Path $bin 'gg-core-cli.cmd'), "$cmd`r`n", (New-Object System.Text.UTF8Encoding $false))
}

function New-GgRule($Identity, [string]$Rights) {
  New-Object System.Security.AccessControl.FileSystemAccessRule($Identity,
    [System.Security.AccessControl.FileSystemRights]$Rights, 'ContainerInherit,ObjectInherit', 'None', 'Allow')
}

function Resolve-GgAccount([string]$Account) {
  $id = New-Object System.Security.Principal.NTAccount($Account)
  try { $id.Translate([System.Security.Principal.SecurityIdentifier]) | Out-Null }
  catch { throw "account '$Account' cannot be resolved on this host" }
  $id
}

<#
.SYNOPSIS
  Replace a directory's DACL with a protected (non-inherited) one granting
  only the given rules. Owner and SACL are not changed.
#>
function Set-GgProtectedAcl([string]$Path, $Rules) {
  $acl = New-Object System.Security.AccessControl.DirectorySecurity
  $acl.SetAccessRuleProtection($true, $false)
  foreach ($rule in $Rules) { $acl.AddAccessRule($rule) }
  $directory = Get-Item -LiteralPath $Path -Force
  # .NET Framework exposes an instance method; modern .NET uses extensions.
  if ($PSVersionTable.PSVersion.Major -ge 6) {
    [System.IO.FileSystemAclExtensions]::SetAccessControl($directory, $acl)
  } else {
    $directory.SetAccessControl($acl)
  }
}

<#
.SYNOPSIS
  Data root: SYSTEM and Administrators full control, the daemon account
  $AccountRights (read/execute for a service account; full control when the
  daemon runs as the installing user). state\: the daemon account only, like
  the protected owner-only DACL the daemon creates for its switch journal.
#>
function Set-GgDataAcl([string]$DataDir, [string]$Account, [string]$AccountRights = 'ReadAndExecute') {
  $svc = Resolve-GgAccount $Account
  $system = New-Object System.Security.Principal.SecurityIdentifier('S-1-5-18')
  $admins = New-Object System.Security.Principal.SecurityIdentifier('S-1-5-32-544')
  Set-GgProtectedAcl $DataDir @((New-GgRule $system 'FullControl'), (New-GgRule $admins 'FullControl'),
    (New-GgRule $svc $AccountRights))
  Set-GgProtectedAcl (Join-Path $DataDir 'state') @((New-GgRule $svc 'FullControl'))
}

<#
.SYNOPSIS
  Return diagnostic codes for a state directory DACL that differs from the
  single inheritable FullControl allow ACE created by the installer/runtime.
  This is a DACL shape check, not an effective-access or owner/SACL audit.
#>
function Get-GgStateAclProblem(
  [System.Security.AccessControl.RawSecurityDescriptor]$Descriptor,
  [System.Security.Principal.SecurityIdentifier]$Sid
) {
  $flags = [int]$Descriptor.ControlFlags
  if (-not ($flags -band [int][System.Security.AccessControl.ControlFlags]::DiscretionaryAclProtected)) {
    'DACL inherits from its parent (must be protected)'
  }
  $dacl = $Descriptor.DiscretionaryAcl
  if (-not ($flags -band [int][System.Security.AccessControl.ControlFlags]::DiscretionaryAclPresent) -or $null -eq $dacl) {
    'missing or null DACL'; return
  }
  if ($dacl.Count -ne 1) { 'expected exactly one state ACE' }
  # AceFlags is byte-backed; Windows PowerShell 5.1 cannot reliably apply
  # bitwise operators directly to that enum. Compare integral masks instead.
  $expectedFlags = ([int][System.Security.AccessControl.AceFlags]::ContainerInherit) -bor ([int][System.Security.AccessControl.AceFlags]::ObjectInherit)
  foreach ($ace in $dacl) {
    if ($ace -isnot [System.Security.AccessControl.CommonAce] -or $ace.IsCallback) {
      'unsupported state ACE'; continue
    }
    if (-not $Sid.Equals($ace.SecurityIdentifier)) {
      "extra access for $($ace.SecurityIdentifier.Value)"; continue
    }
    if ($ace.AceQualifier -ne [System.Security.AccessControl.AceQualifier]::AccessAllowed) {
      'state ACE must allow access'
    }
    if ($ace.AccessMask -ne [int][System.Security.AccessControl.FileSystemRights]::FullControl) {
      'state ACE must grant FullControl'
    }
    if ([int]$ace.AceFlags -ne $expectedFlags) {
      'state ACE must apply to directory and descendants without restriction'
    }
  }
}

<#
.SYNOPSIS
  '' when $Path carries a valid Authenticode signature whose signer common
  name is exactly 'MythologIQ Labs, LLC'; otherwise the reason it does not.
#>
function Get-GgSignatureProblem([string]$Path) {
  $sig = Get-AuthenticodeSignature -LiteralPath $Path
  if ($sig.Status -ne [System.Management.Automation.SignatureStatus]::Valid) {
    return "$([System.IO.Path]::GetFileName($Path)): signature status $($sig.Status)"
  }
  $nameType = [System.Security.Cryptography.X509Certificates.X509NameType]::SimpleName
  $cn = $sig.SignerCertificate.GetNameInfo($nameType, $false)
  if ($cn -cne $script:Signer) { return "$([System.IO.Path]::GetFileName($Path)): signer '$cn' is not '$script:Signer'" }
  ''
}

<#
.SYNOPSIS
  Problems for every GG-CORE-built binary (gg-core-cli.exe, gg_core.dll)
  present in $Directory. Microsoft runtime DLLs keep Microsoft signatures
  and are checked by scripts/verify-windows-msvc-runtime.ps1 instead.
#>
function Get-GgReleaseSignatureProblem([string]$Directory) {
  $problems = @()
  foreach ($name in @('gg-core-cli.exe', 'gg_core.dll')) {
    $path = Join-Path $Directory $name
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { continue }
    $problem = Get-GgSignatureProblem $path
    if ($problem) { $problems += $problem }
  }
  , $problems
}

Export-ModuleMember -Function Get-GgPointer, Set-GgPointer, Write-GgLauncher, Resolve-GgAccount,
  Set-GgDataAcl, Get-GgStateAclProblem, Get-GgSignatureProblem, Get-GgReleaseSignatureProblem
