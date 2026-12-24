# Assemble the GG-CORE Qwen4 development package from a signed GPU stage (#289).
# -StageDir holds bin\ with the signed gg-core-cli.exe and NVIDIA's CUDA DLLs,
# as produced by the VM CUDA stage and Sign-DevStage.ps1. Nothing is built,
# downloaded or signed here.
param(
    [Parameter(Mandatory)][string]$StageDir,
    [Parameter(Mandatory)][string]$OutDir,
    [Parameter(Mandatory)][string]$Repo,
    [Parameter(Mandatory)][string]$Receipt,
    # Commit the stage was built from; core-runtime must be identical at HEAD.
    [Parameter(Mandatory)][string]$BuildSha
)
$ErrorActionPreference = 'Stop'
function Assert-GgReceipt([string]$Dir, [string]$Evidence) {
    $run = Get-Content -LiteralPath $Evidence -Raw | ConvertFrom-Json
    $expectedSteps = 'serve generate reasoning repeat multi_turn long_prompt stream cancel refused_recovery status unload restart'.Split(' ')
    if ($run.schema -cne 'gg-core-qwen4-functional-dev-v2' -or $run.classification -cne 'DEV-RUN' -or
        $run.n_ctx -ne 8192 -or $run.verdict -cne 'PASS' -or $run.gpu_reclamation.verdict -cne 'PASS' -or
        $null -eq $run.gpu_reclamation.failures -or @($run.gpu_reclamation.failures).Count -ne 0 -or
        $run.stage_rechecked -isnot [bool] -or -not $run.stage_rechecked -or
        $run.PSObject.Properties['stage_error'] -or $null -eq $run.stage_sha256) {
        throw 'Missing or failed stage evidence. Run the signed 8K development journey with this checkout.'
    }
    foreach ($step in $expectedSteps) {
        if ($run.steps.$step -cne 'PASS') { throw "Missing or failed development step: $step" }
    }
    foreach ($name in 'gg-core-cli.exe', 'cudart64_12.dll', 'cublas64_12.dll', 'cublasLt64_12.dll') {
        $key = "bin/$name"
        $actual = (Get-FileHash -LiteralPath (Join-Path $Dir $key) -Algorithm SHA256).Hash
        if ($actual -ne $run.stage_sha256.$key) { throw "8K receipt does not match $name" }
    }
}
Assert-GgReceipt $StageDir $Receipt
$sha = (git -C $Repo rev-parse HEAD).Trim()
if (git -C $Repo status --porcelain) { throw 'source tree is not clean' }
git -C $Repo diff --quiet $BuildSha HEAD -- core-runtime
if ($LASTEXITCODE) { throw "core-runtime differs between $BuildSha and HEAD" }
$BuildSha = (git -C $Repo rev-parse $BuildSha).Trim()
$name = "gg-core-qwen4-dev-$($BuildSha.Substring(0, 7))"
$root = Join-Path $OutDir $name
if (Test-Path $root) { throw "$root exists" }
$here = $PSScriptRoot
$sourceRoot = Split-Path -Parent (Split-Path -Parent $here)
New-Item -ItemType Directory (Join-Path $root 'bin\models\qwen4'), (Join-Path $root 'scripts') | Out-Null
foreach ($f in 'gg-core-cli.exe', 'cudart64_12.dll', 'cublas64_12.dll', 'cublasLt64_12.dll') {
    Copy-Item (Join-Path $StageDir "bin\$f") (Join-Path $root 'bin')
}
Copy-Item (Join-Path $here 'scripts\*') (Join-Path $root 'scripts')
Copy-Item (Join-Path $here 'README.md') $root
foreach ($document in 'LICENSE', 'NOTICE') {
    Copy-Item -LiteralPath (Join-Path $sourceRoot $document) -Destination $root -ErrorAction Stop
}
$stagedReceipt = Join-Path $root 'evidence-functional-8k.json'
Copy-Item -LiteralPath $Receipt -Destination $stagedReceipt
Assert-GgReceipt $root $stagedReceipt
Copy-Item (Join-Path $here 'qwen4.manifest.json') (Join-Path $root 'bin\models\qwen4\Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf.manifest.json')
& (Join-Path $here 'Write-Provenance.ps1') -Root $root -Repo $Repo -Sha $sha -BuildSha $BuildSha -Receipt $stagedReceipt
Push-Location $root
try {
    Get-ChildItem -Recurse -File | Where-Object Name -ne 'SHA256SUMS' | ForEach-Object {
        $rel = (Resolve-Path -Relative $_.FullName).TrimStart('.', '\')
        '{0}  {1}' -f (Get-FileHash $_.FullName).Hash.ToLower(), $rel
    } | Set-Content SHA256SUMS -Encoding ascii
} finally { Pop-Location }
& (Join-Path $root 'scripts\Test-Package.ps1')
if ($LASTEXITCODE) { throw 'package verification failed' }
Compress-Archive -Path $root -DestinationPath "$root.zip"
'{0}  {1}' -f (Get-FileHash "$root.zip").Hash.ToLower(), "$name.zip" | Set-Content "$root.zip.sha256" -Encoding ascii
"PACKAGE=$root.zip"
