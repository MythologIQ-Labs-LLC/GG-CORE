# Verify every packaged file against SHA256SUMS and
# gg-core-cli.exe's Authenticode signature (MythologIQ Labs, LLC).
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$bad = 0
# Require the same payload names as the offline ZIP preflight. Installed
# model weights and local logs are deliberately outside the package inventory.
$required = @(
    'PROVENANCE.json'
    'README.md'
    'LICENSE'
    'NOTICE'
    'bin/cublas64_12.dll'
    'bin/cublasLt64_12.dll'
    'bin/cudart64_12.dll'
    'bin/gg-core-cli.exe'
    'bin/models/qwen4/Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf.manifest.json'
    'evidence-functional-8k.json'
    'scripts/GgCoreChat.ps1'
    'scripts/GgCoreDev.psm1'
    'scripts/Install-Qwen4Model.ps1'
    'scripts/Start-GgCore.ps1'
    'scripts/Test-Package.ps1'
    'scripts/gg.ps1'
)
$seen = @{}
foreach ($line in Get-Content -LiteralPath (Join-Path $root 'SHA256SUMS')) {
    if ($line -cnotmatch '^([0-9a-f]{64})  (.+)$') { throw 'Malformed SHA256SUMS entry.' }
    $hash = $Matches[1]
    $rel = $Matches[2].Replace('\', '/')
    if ($rel -cnotin $required -or $seen.ContainsKey($rel)) {
        throw 'Unexpected or duplicate SHA256SUMS entry.'
    }
    $seen[$rel] = $true
    $path = Join-Path $root $rel
    if (-not [IO.File]::Exists($path) -or ([IO.FileInfo]::new($path)).Length -eq 0) {
        throw "Missing or empty package file: $rel"
    }
    $actual = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -cne $hash) { $bad++; Write-Host "HASH MISMATCH $rel" }
}
foreach ($rel in $required) {
    if (-not $seen.ContainsKey($rel)) { throw "Missing SHA256SUMS entry: $rel" }
}
# NVIDIA ships the CUDA 12.9 runtime DLLs without an embedded Authenticode
# signature; they are pinned by SHA256SUMS above. gg-core-cli.exe must carry
# a valid MythologIQ Labs, LLC signature.
$sig = Get-AuthenticodeSignature -LiteralPath (Join-Path $root 'bin\gg-core-cli.exe')
$ok = $sig.Status -eq 'Valid' -and $sig.SignerCertificate.Subject -match 'O="?MythologIQ Labs, LLC"?(,|$)'
if (-not $ok) { $bad++ }
Write-Host ("gg-core-cli.exe: {0} {1}" -f $sig.Status, $(if ($ok) { 'signer OK' } else { 'SIGNER WRONG' }))
if ($bad) { Write-Host "FAILED: $bad problem(s)"; exit 1 }
Write-Host 'Package verified: hashes and signatures OK.'
