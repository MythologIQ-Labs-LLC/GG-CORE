#Requires -Version 5.1
<#
.SYNOPSIS
  Package hashing, manifest formatting and verification for GG-CORE offline
  packages (gg-core-offline-package/v1). Shared by the Windows packaging
  scripts; byte-compatible with lib/pkg-common.sh. No network access.
#>
Set-StrictMode -Version Latest

$script:Schema = 'gg-core-offline-package/v1'
$script:ManifestName = 'gg-core-package.json'
$script:SumsName = 'SHA256SUMS'
$script:VersionRe = '^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$'
$script:Hex64Re = '^[0-9a-f]{64}$'
$script:RelPathRe = '^[A-Za-z0-9._-]+(/[A-Za-z0-9._-]+)*$'

function Get-GgPackageNames {
  @{ Schema = $script:Schema; Manifest = $script:ManifestName; Sums = $script:SumsName }
}

function Get-GgSha256([string]$Path) {
  # Use the framework's streaming implementation, not an optional
  # PowerShell cmdlet/module. Resolve a literal FileSystem file first so
  # PowerShell-relative paths are not interpreted against the process CWD.
  $item = Get-Item -LiteralPath $Path -Force -ErrorAction Stop
  if ($item -isnot [System.IO.FileInfo] -or
      ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {
    throw "SHA-256 requires a regular file: $Path"
  }
  $stream = $null
  $sha = $null
  try {
    $stream = [System.IO.File]::Open($item.FullName, [System.IO.FileMode]::Open,
      [System.IO.FileAccess]::Read, [System.IO.FileShare]::Read)
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $digest = $sha.ComputeHash($stream)
    if ($digest.Length -ne 32) { throw 'SHA-256 digest length mismatch' }
    return [System.BitConverter]::ToString($digest).Replace('-', '').ToLowerInvariant()
  } finally {
    try {
      if ($null -ne $sha) { $sha.Dispose() }
    } finally {
      if ($null -ne $stream) { $stream.Dispose() }
    }
  }
}

function Test-GgVersion([string]$Version) { $Version -cmatch $script:VersionRe }

function Test-GgHex64([string]$Value) { $Value -cmatch $script:Hex64Re }

function Test-GgRelPath([string]$Path) {
  if ($Path -cnotmatch $script:RelPathRe) { return $false }
  $wrapped = "/$Path/"
  -not ($wrapped.Contains('/../') -or $wrapped.Contains('/./'))
}

function Get-GgHostTarget {
  $arch = $env:PROCESSOR_ARCHITEW6432
  if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
  switch ($arch) {
    'AMD64' { return 'windows-x86_64' }
    'ARM64' { return 'windows-aarch64' }
    default { return "windows-$($arch.ToLowerInvariant())" }
  }
}

function Write-GgTextFile([string]$Path, [string]$Text) {
  [System.IO.File]::WriteAllText($Path, $Text, (New-Object System.Text.UTF8Encoding $false))
}

# Every entry under $Root, never descending into reparse points.
function Get-GgTreeEntry([string]$Root) {
  $stack = New-Object System.Collections.Stack
  $stack.Push((Get-Item -LiteralPath $Root -Force))
  $out = New-Object System.Collections.Generic.List[System.IO.FileSystemInfo]
  while ($stack.Count -gt 0) {
    $dir = $stack.Pop()
    foreach ($entry in $dir.EnumerateFileSystemInfos()) {
      $out.Add($entry)
      $isLink = [bool]($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint)
      if (($entry -is [System.IO.DirectoryInfo]) -and -not $isLink) { $stack.Push($entry) }
    }
  }
  , $out
}

# Sorted ('/'-separated, ordinal) relative paths of all regular files.
function Get-GgPackageFile([string]$Root) {
  $full = (Get-Item -LiteralPath $Root -Force).FullName.TrimEnd('\') + '\'
  $paths = New-Object System.Collections.Generic.List[string]
  foreach ($entry in (Get-GgTreeEntry $Root)) {
    if ($entry.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
      throw "package contains a reparse point (symlink/junction): $($entry.FullName)"
    }
    if ($entry -is [System.IO.FileInfo]) { $paths.Add($entry.FullName.Substring($full.Length).Replace('\', '/')) }
  }
  [string[]]$sorted = $paths.ToArray()
  [Array]::Sort($sorted, [StringComparer]::Ordinal)
  , $sorted
}

function Read-GgSums([string]$Directory) {
  $text = [System.IO.File]::ReadAllText((Join-Path $Directory $script:SumsName))
  if ($text.Contains("`r")) { throw "$script:SumsName must use LF line endings" }
  $sums = [ordered]@{}
  foreach ($line in ($text.TrimEnd("`n") -split "`n")) {
    if ($line -cnotmatch '^([0-9a-f]{64})  (.+)$') { throw "malformed $script:SumsName line" }
    $digest, $path = $Matches[1], $Matches[2]
    if (-not (Test-GgRelPath $path) -or $path -ceq $script:SumsName) { throw "unsafe $script:SumsName entry: $path" }
    if ($sums.Contains($path)) { throw "duplicate $script:SumsName entry: $path" }
    $file = Join-Path $Directory $path
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "listed file missing: $path" }
    if ((Get-GgSha256 $file) -cne $digest) { throw "digest mismatch: $path" }
    $sums[$path] = $digest
  }
  if ($sums.Count -eq 0) { throw "$script:SumsName is empty" }
  $sums
}

function Assert-GgListed($Sums, [string[]]$Files) {
  [string[]]$expected = @($Sums.Keys) + $script:SumsName
  [Array]::Sort($expected, [StringComparer]::Ordinal)
  if (($expected -join "`n") -cne ($Files -join "`n")) {
    throw "package files differ from $script:SumsName (unlisted or missing entries)"
  }
}

function Assert-GgManifestFile($Manifest, $Sums, [string]$Directory) {
  $seen = @{}
  foreach ($f in @($Manifest.files)) {
    if (-not (Test-GgRelPath $f.path) -or $seen.ContainsKey($f.path)) { throw "bad manifest path: $($f.path)" }
    $seen[$f.path] = $true
    if (-not $Sums.Contains($f.path) -or $Sums[$f.path] -cne $f.sha256) {
      throw "manifest digest disagrees with ${script:SumsName}: $($f.path)"
    }
    if ((Get-Item -LiteralPath (Join-Path $Directory $f.path)).Length -ne [long]$f.size) {
      throw "size mismatch: $($f.path)"
    }
  }
  if ($seen.Count -ne ($Sums.Count - 1) -or -not $Sums.Contains($script:ManifestName)) {
    throw "manifest file list disagrees with $script:SumsName"
  }
}

function Assert-GgManifest([string]$Directory, $Sums) {
  $raw = [System.IO.File]::ReadAllText((Join-Path $Directory $script:ManifestName))
  $m = $raw | ConvertFrom-Json
  if ($m.schema -cne $script:Schema) { throw "unsupported manifest schema: $($m.schema)" }
  if ($m.name -cne 'GG-CORE') { throw 'manifest is not a GG-CORE package' }
  if (-not (Test-GgVersion $m.version)) { throw "manifest version invalid: $($m.version)" }
  if (-not ($m.target -is [string]) -or -not $m.target) { throw 'manifest target missing' }
  Assert-GgManifestFile -Manifest $m -Sums $Sums -Directory $Directory
  $m
}

<#
.SYNOPSIS
  Verify a package or installed version directory; returns its manifest.
  Throws on any digest, listing, manifest or pin mismatch.
#>
function Test-GgPackage {
  param([Parameter(Mandatory)][string]$Directory, [string]$ManifestSha256 = '')
  $dir = (Get-Item -LiteralPath $Directory -Force)
  if (-not ($dir -is [System.IO.DirectoryInfo]) -or ($dir.Attributes -band [System.IO.FileAttributes]::ReparsePoint)) {
    throw "not a real directory: $Directory"
  }
  foreach ($name in @($script:SumsName, $script:ManifestName)) {
    if (-not (Test-Path -LiteralPath (Join-Path $dir.FullName $name) -PathType Leaf)) { throw "package lacks ${name}: $Directory" }
  }
  $files = Get-GgPackageFile $dir.FullName
  $sums = Read-GgSums $dir.FullName
  Assert-GgListed -Sums $sums -Files $files
  $manifest = Assert-GgManifest -Directory $dir.FullName -Sums $sums
  $pinned = Get-GgSha256 (Join-Path $dir.FullName $script:ManifestName)
  if ($ManifestSha256 -and $pinned -cne $ManifestSha256) { throw 'manifest digest does not match the pinned value' }
  $manifest
}

# Exact manifest text (same bytes as build-release-package.sh would write).
function Format-GgManifest($Identity, [string]$Directory, [string[]]$Files) {
  $features = '[' + ((@($Identity.features) | ForEach-Object { '"' + $_ + '"' }) -join ',') + ']'
  $sb = New-Object System.Text.StringBuilder
  [void]$sb.Append("{`n  `"schema`": `"$script:Schema`",`n  `"name`": `"GG-CORE`",`n")
  [void]$sb.Append("  `"version`": `"$($Identity.version)`",`n  `"commit`": `"$($Identity.commit)`",`n")
  [void]$sb.Append("  `"target`": `"$($Identity.target)`",`n  `"features`": $features,`n")
  [void]$sb.Append("  `"label`": `"$($Identity.label)`",`n  `"authenticode`": `"$($Identity.authenticode)`",`n")
  [void]$sb.Append("  `"source_date_epoch`": $($Identity.source_date_epoch),`n  `"files`": [")
  $entries = foreach ($path in $Files) {
    if (-not (Test-GgRelPath $path)) { throw "unsafe staged path: $path" }
    $file = Join-Path $Directory $path
    "    {`"path`": `"$path`", `"sha256`": `"$(Get-GgSha256 $file)`", `"size`": $((Get-Item -LiteralPath $file).Length)}"
  }
  [void]$sb.Append("`n" + ($entries -join ",`n") + "`n  ]`n}`n")
  $sb.ToString()
}

function Format-GgSums([string]$Directory, [string[]]$Files) {
  $lines = foreach ($path in $Files) { "$(Get-GgSha256 (Join-Path $Directory $path))  $path" }
  ($lines -join "`n") + "`n"
}

Export-ModuleMember -Function Get-GgPackageNames, Get-GgSha256, Test-GgVersion, Test-GgHex64,
  Test-GgRelPath, Get-GgHostTarget, Write-GgTextFile, Get-GgTreeEntry, Get-GgPackageFile, Test-GgPackage,
  Format-GgManifest, Format-GgSums
