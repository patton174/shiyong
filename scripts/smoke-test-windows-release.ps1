[CmdletBinding()]
param(
    [string]$ArchivePath = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ".."))
if ([string]::IsNullOrWhiteSpace($ArchivePath)) {
    $archives = @(Get-ChildItem -LiteralPath (Join-Path $RepoRoot "artifacts/windows") -File -Filter "Shiyong-*-windows-x64-portable.zip" -ErrorAction SilentlyContinue)
    if ($archives.Count -ne 1) {
        throw "Expected exactly one portable release archive, found $($archives.Count)."
    }
    $ArchivePath = $archives[0].FullName
} else {
    $ArchivePath = if ([IO.Path]::IsPathRooted($ArchivePath)) {
        [IO.Path]::GetFullPath($ArchivePath)
    } else {
        [IO.Path]::GetFullPath((Join-Path $RepoRoot $ArchivePath))
    }
}
if (-not (Test-Path -LiteralPath $ArchivePath -PathType Leaf)) {
    throw "Portable release archive not found: $ArchivePath"
}

$TempRoot = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
$SmokeRoot = Join-Path $env:TEMP ("shiyong-release-smoke-{0}-{1}" -f $PID, [Guid]::NewGuid().ToString("N"))
$SmokeRoot = [IO.Path]::GetFullPath($SmokeRoot)
if (-not $SmokeRoot.StartsWith($TempRoot, [StringComparison]::OrdinalIgnoreCase)) {
    throw "Refusing to use a smoke-test directory outside the system temp directory."
}

$process = $null
try {
    New-Item -ItemType Directory -Path $SmokeRoot | Out-Null
    Expand-Archive -LiteralPath $ArchivePath -DestinationPath $SmokeRoot
    $package = Get-ChildItem -LiteralPath $SmokeRoot -Directory | Select-Object -First 1
    if ($null -eq $package) {
        throw "The portable archive has no package root directory."
    }

    foreach ($requiredPath in @(
        "Shiyong.exe",
        "portable.marker",
        "conf/defaults.json",
        "conf/release-manifest.json",
        "lib/shiyong-runtime.dll",
        "lib/shiyong-ai.dll",
        "lib/shiyong-capture.dll",
        "bin/shiyong-ia2-helper.exe",
        "resources/icons/shiyong.ico",
        "resources/legal/THIRD_PARTY_NOTICES.md"
    )) {
        if (-not (Test-Path -LiteralPath (Join-Path $package.FullName $requiredPath) -PathType Leaf)) {
            throw "The portable archive is missing $requiredPath."
        }
    }

    $manifest = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $package.FullName "conf/release-manifest.json") | ConvertFrom-Json
    if ($manifest.schemaVersion -ne 2) {
        throw "Unsupported release manifest schema: $($manifest.schemaVersion)"
    }
    $aiModule = @($manifest.featureModules | Where-Object { $_.name -eq "ai" })
    if ($aiModule.Count -ne 1 -or $aiModule[0].library -ne "lib/shiyong-ai.dll") {
        throw "Release manifest does not declare the AI feature module exactly once."
    }
    $manifestRuntimePath = Join-Path $package.FullName $manifest.runtime.library.Replace('/', [IO.Path]::DirectorySeparatorChar)
    $manifestRuntimeHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $manifestRuntimePath).Hash.ToLowerInvariant()
    if ($manifest.runtime.abiVersion -ne 1 -or $manifest.runtime.sha256 -ne $manifestRuntimeHash) {
        throw "Release manifest runtime ABI or SHA-256 is invalid."
    }
    $manifestAiPath = Join-Path $package.FullName $aiModule[0].library.Replace('/', [IO.Path]::DirectorySeparatorChar)
    $manifestAiHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $manifestAiPath).Hash.ToLowerInvariant()
    if ($aiModule[0].abiVersion -ne 1 -or $aiModule[0].sha256 -ne $manifestAiHash) {
        throw "Release manifest AI ABI or SHA-256 is invalid."
    }
    foreach ($entry in $manifest.files) {
        $relativePath = $entry.path.Replace('/', [IO.Path]::DirectorySeparatorChar)
        $file = Join-Path $package.FullName $relativePath
        $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $file).Hash.ToLowerInvariant()
        if ($hash -ne $entry.sha256) {
            throw "Release manifest hash mismatch: $($entry.path)"
        }
    }

    $aiModulePath = Join-Path $package.FullName "lib/shiyong-ai.dll"
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "test-ai-module.ps1") -LibraryPath $aiModulePath
    if ($LASTEXITCODE -ne 0) {
        throw "The packaged AI module contract self-test failed."
    }

    $qaData = Join-Path $SmokeRoot "qa-data"
    $env:SHIYONG_VISUAL_QA = "1"
    $env:SHIYONG_VISUAL_QA_DATA_DIR = $qaData
    $env:SHIYONG_RELEASE_SMOKE = "1"
    $process = Start-Process -FilePath (Join-Path $package.FullName "Shiyong.exe") -PassThru -WindowStyle Hidden
    $deadline = (Get-Date).AddSeconds(12)
    do {
        Start-Sleep -Milliseconds 250
        $process.Refresh()
        if ($process.HasExited) {
            throw "The release launcher exited early with code $($process.ExitCode)."
        }
    } while (-not (Test-Path -LiteralPath (Join-Path $qaData "frontend-ready.marker")) -and (Get-Date) -lt $deadline)

    if (-not (Test-Path -LiteralPath (Join-Path $qaData "frontend-ready.marker"))) {
        throw "The packaged frontend did not mount and complete a Tauri IPC call within 12 seconds."
    }
    if (-not (Test-Path -LiteralPath (Join-Path $qaData "shiyong.db"))) {
        throw "The dynamically loaded runtime did not initialize its database."
    }
    $process.Refresh()
    $loadedModules = @($process.Modules | ForEach-Object ModuleName)
    if ($loadedModules -contains "shiyong-ai.dll") {
        throw "The AI feature module was loaded before the first AI operation."
    }

    $launcher = Get-Item -LiteralPath (Join-Path $package.FullName "Shiyong.exe")
    $runtime = Get-Item -LiteralPath (Join-Path $package.FullName "lib/shiyong-runtime.dll")
    $ai = Get-Item -LiteralPath (Join-Path $package.FullName "lib/shiyong-ai.dll")
    $capture = Get-Item -LiteralPath (Join-Path $package.FullName "lib/shiyong-capture.dll")
    Write-Host "Windows release smoke test passed."
    Write-Host ("  launcher: {0:N2} MiB" -f ($launcher.Length / 1MB))
    Write-Host ("  runtime:  {0:N2} MiB" -f ($runtime.Length / 1MB))
    Write-Host ("  ai:       {0:N2} MiB (lazy)" -f ($ai.Length / 1MB))
    Write-Host ("  capture:  {0:N2} MiB" -f ($capture.Length / 1MB))
} finally {
    if ($null -ne $process) {
        $process.Refresh()
        if (-not $process.HasExited) {
            Stop-Process -Id $process.Id -Force
            $null = $process.WaitForExit(5000)
        }
    }
    Remove-Item Env:SHIYONG_VISUAL_QA -ErrorAction SilentlyContinue
    Remove-Item Env:SHIYONG_VISUAL_QA_DATA_DIR -ErrorAction SilentlyContinue
    Remove-Item Env:SHIYONG_RELEASE_SMOKE -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $SmokeRoot) {
        for ($attempt = 1; $attempt -le 10; $attempt++) {
            try {
                Remove-Item -LiteralPath $SmokeRoot -Recurse -Force
                break
            } catch {
                if ($attempt -eq 10) {
                    Write-Warning "Smoke-test files could not be removed immediately: $SmokeRoot"
                    break
                }
                Start-Sleep -Milliseconds 200
            }
        }
    }
}
