# Verify the two Qwen4 GGUF files against the package manifest and place them
# next to it (hard link when on the same volume, else copy). Nothing is downloaded.
param([Parameter(Mandatory)][string]$SourceDir, [switch]$Copy)
$ErrorActionPreference = 'Stop'
Import-Module (Join-Path $PSScriptRoot 'GgCoreDev.psm1') -Force
$source = (Resolve-Path -LiteralPath $SourceDir).ProviderPath
$files = @(Get-GgModelFiles)
$pending = @()
foreach ($f in $files) {
    $dst = Join-Path $ModelDir $f.file
    if ([IO.Directory]::Exists($dst)) {
        throw "A directory occupies the model file path '$dst'. Move it aside before retrying."
    }
    if ([IO.File]::Exists($dst)) {
        Assert-GgShard -Path $dst -Spec $f -Hash
        Write-Host "Already verified: $($f.file)"
        continue
    }
    $src = Join-Path $source $f.file
    Assert-GgShard -Path $src -Spec $f
    $pending += @{ spec = $f; src = $src; dst = $dst }
}
if ($pending.Count) {
    $stage = Join-Path $ModelDir ([guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage -ErrorAction Stop | Out-Null
    try {
        foreach ($job in $pending) {
            $tmp = Join-Path $stage $job.spec.file
            $sameVolume = [IO.Path]::GetPathRoot($job.src) -eq [IO.Path]::GetPathRoot($ModelDir)
            if ($sameVolume -and -not $Copy) {
                New-Item -ItemType HardLink -Path $tmp -Target $job.src | Out-Null
            } else {
                [IO.File]::Copy($job.src, $tmp)
            }
            Assert-GgShard -Path $tmp -Spec $job.spec -Hash
        }
        # Publish only verified files. Move never replaces a concurrent install.
        foreach ($job in $pending) {
            [IO.File]::Move((Join-Path $stage $job.spec.file), $job.dst)
        }
    } finally {
        foreach ($job in $pending) {
            [IO.File]::Delete((Join-Path $stage $job.spec.file))
        }
        [IO.Directory]::Delete($stage)
    }
}
Write-Host 'Model files verified and installed. GG-CORE re-verifies them on every load.'
