# Write PROVENANCE.json for a Qwen4 development package (called by New-Qwen4DevPackage.ps1).
param([string]$Root, [string]$Repo, [string]$Sha, [string]$BuildSha, [string]$Receipt)
$ErrorActionPreference = 'Stop'
$lock = Join-Path $Repo 'core-runtime\Cargo.lock'
$receiptJson = Get-Content $Receipt -Raw | ConvertFrom-Json
$cli = Join-Path $Root 'bin\gg-core-cli.exe'
$prov = [ordered]@{
    schema         = 'gg-core-dev-package-provenance-v1'
    classification = 'DEVELOPMENT BUILD - not qualified, not a release'
    issue          = 'MythologIQ-Labs-LLC/GG-CORE#289'
    source         = [ordered]@{
        repository = 'MythologIQ-Labs-LLC/GG-CORE'
        branch     = (git -C $Repo rev-parse --abbrev-ref HEAD).Trim()
        build_commit   = $BuildSha
        package_commit = $Sha
        cargo_lock_sha256 = (Get-FileHash $lock).Hash.ToLower()
    }
    dependencies   = [ordered]@{
        'llama-cpp-2' = 'git+https://github.com/dialai-ca/llama-cpp-rs@8057364c9055b371cd81a5a37d4b3c1cf5e7df7b (0.1.162)'
        'llama.cpp'   = 'vendored by llama-cpp-sys-2 at 1579b02 (v1.1.1)'
        source_admission = 'pending independent security, licensing and source-admission review'
    }
    build          = [ordered]@{
        host     = 'ggcore-qual air-gapped Hyper-V VM (no network adapter)'
        features = 'gguf-cuda'
        cuda     = '12.9 (nvcc, cudart, cuBLAS; nvml_dev headers)'
        profile  = 'release'
    }
    signing        = [ordered]@{
        'gg-core-cli.exe' = (Get-AuthenticodeSignature $cli).SignerCertificate.Subject
        policy = 'local development signing exception approved by the owner 2026-12-17; not distributed'
        cuda_dlls = 'unmodified NVIDIA CUDA 12.9 redistributables from the hash-verified installer; no embedded signature; pinned in SHA256SUMS'
    }
    model          = 'ISTA-DASLab/Qwen4-35B-A3B-GSQ-RCO-GGUF@38e9fe264223145a2c0b52e77d569da0a1161e9f (not included)'
    functional_run = [ordered]@{
        receipt_sha256 = (Get-FileHash $Receipt).Hash.ToLower()
        verdict        = $receiptJson.verdict
        steps          = $receiptJson.steps
    }
}
$prov | ConvertTo-Json -Depth 6 | Set-Content (Join-Path $Root 'PROVENANCE.json') -Encoding utf8
