#Requires -Version 5.1
# Native regression: run under both Windows PowerShell 5.1 and PowerShell 7.
# Only a fresh disposable directory is modified; no service or daemon is run.
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'lib\GgCoreInstall.psm1') -Force

function Assert-ExactAcl([string]$Path, [string[]]$Expected, [string]$Owner) {
  $acl = Get-Acl -LiteralPath $Path
  if (-not $acl.AreAccessRulesProtected -or $acl.Owner -cne $Owner) {
    throw 'DACL protection or owner changed'
  }
  $rules = @($acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier]))
  $actual = @($rules | ForEach-Object { $_.IdentityReference.Value } | Sort-Object -Unique)
  if (($actual -join ',') -cne (($Expected | Sort-Object -Unique) -join ',')) {
    throw 'unexpected DACL principals'
  }
  foreach ($rule in $rules) {
    if ($rule.IsInherited -or $rule.AccessControlType -ne 'Allow' -or
        $rule.FileSystemRights -ne [System.Security.AccessControl.FileSystemRights]::FullControl) {
      throw 'unexpected DACL rights or inheritance'
    }
    if ($rule.InheritanceFlags -ne 'ContainerInherit, ObjectInherit' -or
        $rule.PropagationFlags -ne 'None') { throw 'unexpected ACE propagation' }
  }
}

function Invoke-Recovery([string]$Root, [string]$Account) {
  $shell = (Get-Process -Id $PID).Path
  $script = Join-Path $PSScriptRoot 'recover-state.ps1'
  $output = @(& $shell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $script -DataDir $Root -ServiceAccount $Account)
  [pscustomobject]@{ Code = $LASTEXITCODE; Text = $output -join "`n" }
}

# Exercise dangerous ACL shapes in memory, never lock the test account out of
# a real directory. The real filesystem positive and foreign-ACE cases follow.
function Assert-StateDescriptor([string]$Sddl, [string]$Expected = '') {
  $descriptor = [System.Security.AccessControl.RawSecurityDescriptor]::new($Sddl)
  $sid = [System.Security.Principal.SecurityIdentifier]::new('S-1-5-21-100-200-300-1001')
  $problems = @(Get-GgStateAclProblem -Descriptor $descriptor -Sid $sid)
  if ($Expected) {
    if ($problems -notcontains $Expected) { throw "descriptor was not rejected as expected: $Sddl ($problems)" }
  } elseif ($problems.Count -ne 0) { throw "valid descriptor rejected: $problems" }
}

$testSid = 'S-1-5-21-100-200-300-1001'
$validAce = "(A;OICI;FA;;;$testSid)"
Assert-StateDescriptor "D:P$validAce"
Assert-StateDescriptor 'D:P' 'expected exactly one state ACE'
Assert-StateDescriptor 'O:SY' 'missing or null DACL'
Assert-StateDescriptor "D:$validAce" 'DACL inherits from its parent (must be protected)'
Assert-StateDescriptor "D:P(D;OICI;FA;;;$testSid)" 'state ACE must allow access'
Assert-StateDescriptor "D:P(A;OICI;FR;;;$testSid)" 'state ACE must grant FullControl'
Assert-StateDescriptor "D:P(A;;FA;;;$testSid)" 'state ACE must apply to directory and descendants without restriction'
Assert-StateDescriptor "D:P(A;OICIIO;FA;;;$testSid)" 'state ACE must apply to directory and descendants without restriction'
Assert-StateDescriptor "D:P(A;OICIID;FA;;;$testSid)" 'state ACE must apply to directory and descendants without restriction'
Assert-StateDescriptor "D:P$validAce(A;OICI;FR;;;WD)" 'extra access for S-1-1-0'
Assert-StateDescriptor "D:P$validAce$validAce" 'expected exactly one state ACE'
Write-Output 'PACKAGING_ACL_DESCRIPTOR_CASES=11'

$root = Join-Path ([System.IO.Path]::GetTempPath()) ("gg-core-acl-test-" + [guid]::NewGuid())
$state = Join-Path $root 'state'
try {
  New-Item -ItemType Directory -Path $root | Out-Null
  New-Item -ItemType Directory -Path $state | Out-Null
  $identity = [System.Security.Principal.WindowsIdentity]::GetCurrent()
  $account = $identity.Name
  $sid = $identity.User.Value
  $rootOwner = (Get-Acl -LiteralPath $root).Owner
  $stateOwner = (Get-Acl -LiteralPath $state).Owner
  Set-GgDataAcl -DataDir $root -Account $account -AccountRights 'FullControl'
  Assert-ExactAcl $root @('S-1-5-18', 'S-1-5-32-544', $sid) $rootOwner
  Assert-ExactAcl $state @($sid) $stateOwner
  $good = Invoke-Recovery $root $account
  if ($good.Code -ne 0 -or $good.Text -notmatch 'recover-state: no problems found') {
    throw 'recovery rejected protected owner-only state'
  }
  # Red control: grant one foreign principal read access to the empty fixture.
  $acl = Get-Acl -LiteralPath $state
  $everyone = New-Object System.Security.Principal.SecurityIdentifier('S-1-1-0')
  $rule = New-Object System.Security.AccessControl.FileSystemAccessRule($everyone, 'Read', 'Allow')
  $acl.AddAccessRule($rule)
  Set-Acl -LiteralPath $state -AclObject $acl
  $bad = Invoke-Recovery $root $account
  if ($bad.Code -ne 1 -or $bad.Text -notmatch 'state: FAIL extra access') {
    throw 'recovery did not reject foreign state ACE'
  }
  Write-Output ("PACKAGING_ACL_COMPAT=PASS shell=" + $PSVersionTable.PSVersion)
} finally {
  if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
