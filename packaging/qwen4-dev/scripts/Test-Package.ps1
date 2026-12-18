# Verify every packaged file against SHA256SUMS and every executable's
# Authenticode signature (GG-CORE: MythologIQ Labs, LLC; CUDA DLLs: NVIDIA).
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$bad = 0
foreach ($line in Get-Content (Join-Path $root 'SHA256SUMS')) {
    $hash, $rel = $line -split '\s+', 2
    $actual = (Get-FileHash (Join-Path $root $rel) -Algorithm SHA256).Hash.ToLower()
    if ($actual -ne $hash) { $bad++; Write-Host "HASH MISMATCH $rel" }
}
$expect = @{ 'gg-core-cli.exe' = 'O="?MythologIQ Labs, LLC"?(,|$)'; 'cudart64_12.dll' = 'O=NVIDIA'
             'cublas64_12.dll' = 'O=NVIDIA'; 'cublasLt64_12.dll' = 'O=NVIDIA' }
foreach ($name in $expect.Keys) {
    $sig = Get-AuthenticodeSignature (Join-Path $root "bin\$name")
    $ok = $sig.Status -eq 'Valid' -and $sig.SignerCertificate.Subject -match $expect[$name]
    if (-not $ok) { $bad++ }
    Write-Host ("{0}: {1} {2}" -f $name, $sig.Status, $(if ($ok) { 'signer OK' } else { 'SIGNER WRONG' }))
}
if ($bad) { Write-Host "FAILED: $bad problem(s)"; exit 1 }
Write-Host 'Package verified: hashes and signatures OK.'
