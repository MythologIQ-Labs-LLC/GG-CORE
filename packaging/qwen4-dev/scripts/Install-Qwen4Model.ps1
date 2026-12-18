# Verify the two Qwen4 GGUF files against the package manifest and place them
# next to it (hard link when on the same volume, else copy). Nothing is downloaded.
param([Parameter(Mandatory)][string]$SourceDir, [switch]$Copy)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'GgCoreDev.psm1') -Force
$manifest = Get-Content (Join-Path $ModelDir "$FirstFile.manifest.json") -Raw | ConvertFrom-Json
$files = @(@{ file = $FirstFile; sha256 = $manifest.sha256; size_bytes = $manifest.size_bytes }) +
    @($manifest.shards | ForEach-Object { @{ file = $_.file; sha256 = $_.sha256; size_bytes = $_.size_bytes } })
foreach ($f in $files) {
    $src = Join-Path $SourceDir $f.file
    if ((Get-Item $src).Length -ne $f.size_bytes) { throw "size mismatch: $($f.file)" }
    Write-Host "hashing $($f.file) ..."
    if ((Get-FileHash $src -Algorithm SHA256).Hash -ne $f.sha256) { throw "sha256 mismatch: $($f.file)" }
    $dst = Join-Path $ModelDir $f.file
    if (Test-Path $dst) { Remove-Item $dst }
    $sameVolume = [IO.Path]::GetPathRoot((Resolve-Path $src)) -eq [IO.Path]::GetPathRoot($ModelDir)
    if ($sameVolume -and -not $Copy) { New-Item -ItemType HardLink -Path $dst -Target $src | Out-Null }
    else { Copy-Item $src $dst }
    Write-Host "installed $($f.file)"
}
Write-Host 'Model files verified and installed. GG-CORE re-verifies them on every load.'
