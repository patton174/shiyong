[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ".."))
$DesktopRoot = Join-Path $RepoRoot "apps/desktop"
$TargetRoot = Join-Path $RepoRoot "target/debug"

Push-Location $RepoRoot
try {
    & cargo.exe build --locked -p shiyong-ai-plugin -p shiyong-capture-plugin
    if ($LASTEXITCODE -ne 0) {
        throw "Feature module development build failed."
    }
} finally {
    Pop-Location
}

$libraryDirectory = Join-Path $TargetRoot "lib"
$binaryDirectory = Join-Path $TargetRoot "bin"
New-Item -ItemType Directory -Path $libraryDirectory -Force | Out-Null
New-Item -ItemType Directory -Path $binaryDirectory -Force | Out-Null

$modules = @(
    [pscustomobject]@{ Source = Join-Path $TargetRoot "shiyong_ai.dll"; Destination = Join-Path $libraryDirectory "shiyong-ai.dll" },
    [pscustomobject]@{ Source = Join-Path $TargetRoot "shiyong_capture.dll"; Destination = Join-Path $libraryDirectory "shiyong-capture.dll" },
    [pscustomobject]@{ Source = Join-Path $TargetRoot "shiyong-ia2-helper.exe"; Destination = Join-Path $binaryDirectory "shiyong-ia2-helper.exe" }
)
foreach ($module in $modules) {
    if (-not (Test-Path -LiteralPath $module.Source -PathType Leaf)) {
        throw "Development module output is missing: $($module.Source)"
    }
    Copy-Item -LiteralPath $module.Source -Destination $module.Destination -Force
}

Push-Location $DesktopRoot
try {
    & npm.cmd run dev
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
