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
$sha = (git -C $Repo rev-parse HEAD).Trim()
if (git -C $Repo status --porcelain) { throw 'source tree is not clean' }
git -C $Repo diff --quiet $BuildSha HEAD -- core-runtime
if ($LASTEXITCODE) { throw "core-runtime differs between $BuildSha and HEAD" }
$BuildSha = (git -C $Repo rev-parse $BuildSha).Trim()
$name = "gg-core-qwen4-dev-$($BuildSha.Substring(0, 7))"
$root = Join-Path $OutDir $name
if (Test-Path $root) { throw "$root exists" }
$here = $PSScriptRoot
New-Item -ItemType Directory (Join-Path $root 'bin\models\qwen4'), (Join-Path $root 'scripts') | Out-Null
foreach ($f in 'gg-core-cli.exe', 'cudart64_12.dll', 'cublas64_12.dll', 'cublasLt64_12.dll') {
    Copy-Item (Join-Path $StageDir "bin\$f") (Join-Path $root 'bin')
}
Copy-Item (Join-Path $here 'scripts\*') (Join-Path $root 'scripts')
Copy-Item (Join-Path $here 'README.md') $root
Copy-Item $Receipt (Join-Path $root 'evidence-functional-8k.json')
Copy-Item (Join-Path $here 'qwen4.manifest.json') (Join-Path $root 'bin\models\qwen4\Qwen4-35B-A3B-GSQ-RCO-IQ3_XXS-00001-of-00002.gguf.manifest.json')
& (Join-Path $here 'Write-Provenance.ps1') -Root $root -Repo $Repo -Sha $sha -BuildSha $BuildSha -Receipt $Receipt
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
