# Verify every packaged file against SHA256SUMS and
# gg-core-cli.exe's Authenticode signature (MythologIQ Labs, LLC).
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$bad = 0
foreach ($line in Get-Content (Join-Path $root 'SHA256SUMS')) {
    $hash, $rel = $line -split '\s+', 2
    $actual = (Get-FileHash (Join-Path $root $rel) -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $hash) { $bad++; Write-Host "HASH MISMATCH $rel" }
}
# NVIDIA ships the CUDA 12.9 runtime DLLs without an embedded Authenticode
# signature; they are pinned by SHA256SUMS above. gg-core-cli.exe must carry
# a valid MythologIQ Labs, LLC signature.
$sig = Get-AuthenticodeSignature (Join-Path $root 'bin\gg-core-cli.exe')
$ok = $sig.Status -eq 'Valid' -and $sig.SignerCertificate.Subject -match 'O="?MythologIQ Labs, LLC"?(,|$)'
if (-not $ok) { $bad++ }
Write-Host ("gg-core-cli.exe: {0} {1}" -f $sig.Status, $(if ($ok) { 'signer OK' } else { 'SIGNER WRONG' }))
if ($bad) { Write-Host "FAILED: $bad problem(s)"; exit 1 }
Write-Host 'Package verified: hashes and signatures OK.'
