[CmdletBinding()]
param(
    [ValidateSet("All", "Zip", "Msi")]
    [string]$Format = "All",

    [ValidateSet("x86_64-pc-windows-msvc")]
    [string]$Target = "x86_64-pc-windows-msvc",

    [string]$OutputDirectory = "artifacts/windows",

    [string]$ExpectedVersion = "",

    [switch]$SkipChecks,

    [switch]$ReuseFrontendDependencies,

    [string]$CertificateThumbprint = "",

    [string]$TimestampUrl = "http://timestamp.digicert.com"
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$ReleaseLockStream = $null

$RepoRoot = [System.IO.Path]::GetFullPath((Join-Path $PSScriptRoot ".."))
$DesktopRoot = Join-Path $RepoRoot "apps/desktop"
$TauriRoot = Join-Path $DesktopRoot "src-tauri"
$LauncherRoot = Join-Path $RepoRoot "apps/windows-launcher"
$TauriCli = Join-Path $DesktopRoot "node_modules/.bin/tauri.cmd"
$RepoDriveRoot = [System.IO.Path]::GetPathRoot($RepoRoot)
$ReleaseScratchRoot = Join-Path $RepoDriveRoot ".shiyong-release-tmp"
$FrontendBuildRoot = Join-Path $ReleaseScratchRoot ("frontend-{0}-{1}" -f $PID, [Guid]::NewGuid().ToString("N"))
$FrontendDependencyRoot = $DesktopRoot
$FrontendDist = Join-Path $DesktopRoot "dist"
$TargetRoot = Join-Path $RepoRoot ("target/{0}/release" -f $Target)
$RuntimeCargoTargetDir = Join-Path $RepoRoot "target/windows-runtime-static"
$RuntimeTargetRoot = Join-Path $RuntimeCargoTargetDir ("{0}/release" -f $Target)
$ArtifactRoot = if ([System.IO.Path]::IsPathRooted($OutputDirectory)) {
    [System.IO.Path]::GetFullPath($OutputDirectory)
} else {
    [System.IO.Path]::GetFullPath((Join-Path $RepoRoot $OutputDirectory))
}

function Invoke-Checked {
    param(
        [Parameter(Mandatory = $true)][string]$FilePath,
        [Parameter(Mandatory = $true)][string[]]$Arguments,
        [Parameter(Mandatory = $true)][string]$WorkingDirectory
    )

    Push-Location $WorkingDirectory
    try {
        Write-Host ("> {0} {1}" -f $FilePath, ($Arguments -join " "))
        $previousErrorActionPreference = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & $FilePath @Arguments 2>&1 | ForEach-Object { Write-Host $_ }
            $exitCode = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previousErrorActionPreference
        }
        if ($exitCode -ne 0) {
            throw "Command failed with exit code ${exitCode}: $FilePath"
        }
    } finally {
        Pop-Location
    }
}

function Assert-ChildPath {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Parent
    )

    $resolvedPath = [System.IO.Path]::GetFullPath($Path)
    $resolvedParent = [System.IO.Path]::GetFullPath($Parent).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar
    if (-not $resolvedPath.StartsWith($resolvedParent, [System.StringComparison]::OrdinalIgnoreCase)) {
        throw "Refusing to modify a path outside the expected release directory: $resolvedPath"
    }
}

function Reset-Directory {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$AllowedParent
    )

    Assert-ChildPath -Path $Path -Parent $AllowedParent
    if (Test-Path -LiteralPath $Path) {
        Remove-Item -LiteralPath $Path -Recurse -Force
    }
    New-Item -ItemType Directory -Path $Path -Force | Out-Null
}

function Clear-ReleaseScratch {
    if (Test-Path -LiteralPath $FrontendBuildRoot) {
        try {
            Assert-ChildPath -Path $FrontendBuildRoot -Parent $ReleaseScratchRoot
            Remove-Item -LiteralPath $FrontendBuildRoot -Recurse -Force
        } catch {
            Write-Warning "Could not remove the isolated frontend workspace: $FrontendBuildRoot"
        }
    }
}

function Read-ReleaseVersion {
    $cargoManifest = Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $RepoRoot "Cargo.toml")
    $workspaceSection = [regex]::Match(
        $cargoManifest,
        '(?ms)^\[workspace\.package\]\s*(.*?)(?=^\[|\z)'
    )
    if (-not $workspaceSection.Success) {
        throw "Cargo.toml does not contain [workspace.package]."
    }
    $cargoVersion = [regex]::Match(
        $workspaceSection.Groups[1].Value,
        '(?m)^version\s*=\s*"([^"]+)"'
    ).Groups[1].Value
    $packageVersion = (Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $DesktopRoot "package.json") | ConvertFrom-Json).version
    $tauriVersion = (Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $TauriRoot "tauri.conf.json") | ConvertFrom-Json).version
    $launcherVersion = (Get-Content -Raw -Encoding UTF8 -LiteralPath (Join-Path $LauncherRoot "tauri.conf.json") | ConvertFrom-Json).version

    if ([string]::IsNullOrWhiteSpace($cargoVersion)) {
        throw "The workspace package version is missing."
    }
    if ($cargoVersion -notmatch '^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$') {
        throw "Windows releases require a stable three-component semantic version: $cargoVersion"
    }
    if ($cargoVersion -ne $packageVersion -or $cargoVersion -ne $tauriVersion -or $cargoVersion -ne $launcherVersion) {
        throw "Release versions must match: Cargo=$cargoVersion package.json=$packageVersion desktop=$tauriVersion launcher=$launcherVersion"
    }
    return $cargoVersion
}

function Build-FrontendIsolated {
    New-Item -ItemType Directory -Path $ReleaseScratchRoot -Force | Out-Null
    Reset-Directory -Path $FrontendBuildRoot -AllowedParent $ReleaseScratchRoot

    Get-ChildItem -LiteralPath $DesktopRoot -Force |
        Where-Object {
            $_.Name -notin @("node_modules", "dist", "src-tauri") -and
            $_.Name -notlike ".dist-*"
        } |
        ForEach-Object {
            Copy-Item -LiteralPath $_.FullName -Destination (Join-Path $FrontendBuildRoot $_.Name) -Recurse -Force
        }

    Invoke-Checked -FilePath "npm.cmd" -Arguments @("ci", "--include=dev", "--no-audit", "--fund=false") -WorkingDirectory $FrontendBuildRoot
    Invoke-Checked -FilePath "npm.cmd" -Arguments @("run", "build") -WorkingDirectory $FrontendBuildRoot

    $isolatedDist = Join-Path $FrontendBuildRoot "dist"
    if (-not (Test-Path -LiteralPath $isolatedDist -PathType Container)) {
        throw "The isolated frontend build did not produce dist/."
    }

    $script:TauriCli = Join-Path $FrontendBuildRoot "node_modules/.bin/tauri.cmd"
    $script:FrontendDependencyRoot = $FrontendBuildRoot
    $script:FrontendDist = $isolatedDist
}

function Find-RuntimeLibrary {
    $candidates = Get-ChildItem -LiteralPath $RuntimeTargetRoot -Recurse -File -Filter "shiyong_runtime.dll" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTimeUtc -Descending
    $runtime = $candidates | Select-Object -First 1
    if ($null -eq $runtime) {
        throw "The release runtime DLL was not produced under $RuntimeTargetRoot."
    }
    return $runtime.FullName
}

function Find-CapturePluginLibrary {
    $plugin = Get-ChildItem -LiteralPath $RuntimeTargetRoot -Recurse -File -Filter "shiyong_capture.dll" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTimeUtc -Descending |
        Select-Object -First 1
    if ($null -eq $plugin) {
        throw "The optional capture plugin DLL was not produced under $RuntimeTargetRoot."
    }
    return $plugin.FullName
}

function Find-AiPluginLibrary {
    $plugin = Get-ChildItem -LiteralPath $RuntimeTargetRoot -Recurse -File -Filter "shiyong_ai.dll" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTimeUtc -Descending |
        Select-Object -First 1
    if ($null -eq $plugin) {
        throw "The AI feature module DLL was not produced under $RuntimeTargetRoot."
    }
    return $plugin.FullName
}

function Find-Ia2Helper {
    $helper = Get-ChildItem -LiteralPath $RuntimeTargetRoot -Recurse -File -Filter "shiyong-ia2-helper.exe" -ErrorAction SilentlyContinue |
        Sort-Object LastWriteTimeUtc -Descending |
        Select-Object -First 1
    if ($null -eq $helper) {
        throw "The IA2 helper executable was not produced under $RuntimeTargetRoot."
    }
    return $helper.FullName
}

function Find-SignTool {
    $command = Get-Command "signtool.exe" -ErrorAction SilentlyContinue
    if ($null -ne $command) {
        return $command.Source
    }

    $kitsRoot = Join-Path ${env:ProgramFiles(x86)} "Windows Kits/10/bin"
    $candidate = Get-ChildItem -LiteralPath $kitsRoot -Recurse -File -Filter "signtool.exe" -ErrorAction SilentlyContinue |
        Where-Object { $_.FullName -match '[\\/]x64[\\/]signtool\.exe$' } |
        Sort-Object FullName -Descending |
        Select-Object -First 1
    if ($null -eq $candidate) {
        throw "A certificate thumbprint was provided, but signtool.exe is unavailable."
    }
    return $candidate.FullName
}

function Find-DumpBin {
    $command = Get-Command "dumpbin.exe" -ErrorAction SilentlyContinue
    if ($null -ne $command) {
        return $command.Source
    }

    $visualStudioRoots = @(
        (Join-Path ${env:ProgramFiles(x86)} "Microsoft Visual Studio/2022"),
        (Join-Path $env:ProgramFiles "Microsoft Visual Studio/2022")
    ) | Where-Object { -not [string]::IsNullOrWhiteSpace($_) -and (Test-Path -LiteralPath $_) }
    $candidate = $visualStudioRoots |
        ForEach-Object {
            Get-ChildItem -LiteralPath $_ -Recurse -File -Filter "dumpbin.exe" -ErrorAction SilentlyContinue
        } |
        Where-Object { $_.FullName -match '[\\/]Hostx64[\\/]x64[\\/]dumpbin\.exe$' } |
        Sort-Object FullName -Descending |
        Select-Object -First 1
    if ($null -eq $candidate) {
        throw "dumpbin.exe is required to verify the release has no private VC Runtime dependency."
    }
    return $candidate.FullName
}

function Assert-NoPrivateVcRuntimeDependency {
    param([Parameter(Mandatory = $true)][string]$Path)

    $dumpBin = Find-DumpBin
    $output = & $dumpBin /nologo /dependents $Path 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "dumpbin failed while inspecting $Path"
    }
    $privateRuntime = @($output | Where-Object { $_ -match '(?i)\bVCRUNTIME\d[^\s]*\.dll\b' })
    if ($privateRuntime.Count -gt 0) {
        throw "Release artifact still depends on a private VC Runtime DLL: $($privateRuntime -join ', ')"
    }
}

function Assert-CapturePluginExports {
    param([Parameter(Mandatory = $true)][string]$Path)

    $dumpBin = Find-DumpBin
    $output = & $dumpBin /nologo /exports $Path 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "dumpbin failed while inspecting capture plugin exports: $Path"
    }
    foreach ($symbol in @(
        "shiyong_capture_abi_version",
        "shiyong_capture_version_hash",
        "shiyong_capture_start",
        "shiyong_capture_now",
        "shiyong_capture_shutdown"
    )) {
        if (-not ($output -match ("\b{0}\b" -f [regex]::Escape($symbol)))) {
            throw "Capture plugin is missing required export: $symbol"
        }
    }
}

function Assert-AiPluginExports {
    param([Parameter(Mandatory = $true)][string]$Path)

    $dumpBin = Find-DumpBin
    $output = & $dumpBin /nologo /exports $Path 2>&1
    if ($LASTEXITCODE -ne 0) {
        throw "dumpbin failed while inspecting AI module exports: $Path"
    }
    foreach ($symbol in @(
        "shiyong_ai_abi_version",
        "shiyong_ai_version_hash",
        "shiyong_ai_capabilities",
        "shiyong_ai_invoke",
        "shiyong_ai_free_buffer",
        "shiyong_ai_self_test"
    )) {
        if (-not ($output -match ("\b{0}\b" -f [regex]::Escape($symbol)))) {
            throw "AI module is missing required export: $symbol"
        }
    }
}

function Assert-AuthenticodeSignature {
    param([Parameter(Mandatory = $true)][string]$Path)

    if ([string]::IsNullOrWhiteSpace($CertificateThumbprint)) {
        return
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $Path
    if ($signature.Status -ne [System.Management.Automation.SignatureStatus]::Valid) {
        throw "Authenticode verification failed for ${Path}: $($signature.StatusMessage)"
    }
    $expectedThumbprint = $CertificateThumbprint.Replace(" ", "").ToUpperInvariant()
    $actualThumbprint = $signature.SignerCertificate.Thumbprint.Replace(" ", "").ToUpperInvariant()
    if ($actualThumbprint -ne $expectedThumbprint) {
        throw "Authenticode signer mismatch for ${Path}: expected $expectedThumbprint, found $actualThumbprint"
    }
    $signTool = Find-SignTool
    Invoke-Checked -FilePath $signTool -Arguments @("verify", "/pa", "/all", $Path) -WorkingDirectory $RepoRoot
}

function Stage-RuntimeLibrary {
    param([Parameter(Mandatory = $true)][string]$Source)

    $stagingDirectory = Join-Path $TargetRoot "package-runtime"
    Reset-Directory -Path $stagingDirectory -AllowedParent $TargetRoot
    $stagedRuntime = Join-Path $stagingDirectory "shiyong-runtime.dll"
    Copy-Item -LiteralPath $Source -Destination $stagedRuntime
    $autoBundledRuntime = Join-Path $TargetRoot "shiyong_runtime.dll"
    if (Test-Path -LiteralPath $autoBundledRuntime -PathType Leaf) {
        Remove-Item -LiteralPath $autoBundledRuntime -Force
    }
    if (-not [string]::IsNullOrWhiteSpace($CertificateThumbprint)) {
        $signTool = Find-SignTool
        Invoke-Checked -FilePath $signTool -Arguments @(
            "sign", "/sha1", $CertificateThumbprint, "/fd", "SHA256",
            "/tr", $TimestampUrl, "/td", "SHA256", $stagedRuntime
        ) -WorkingDirectory $RepoRoot
    }
    return $stagedRuntime
}

function Stage-CaptureComponents {
    param(
        [Parameter(Mandatory = $true)][string]$PluginSource,
        [Parameter(Mandatory = $true)][string]$HelperSource
    )

    $stagingDirectory = Join-Path $TargetRoot "package-runtime"
    New-Item -ItemType Directory -Path (Join-Path $stagingDirectory "lib") -Force | Out-Null
    New-Item -ItemType Directory -Path (Join-Path $stagingDirectory "bin") -Force | Out-Null
    $stagedPlugin = Join-Path $stagingDirectory "lib/shiyong-capture.dll"
    $stagedHelper = Join-Path $stagingDirectory "bin/shiyong-ia2-helper.exe"
    Copy-Item -LiteralPath $PluginSource -Destination $stagedPlugin -Force
    Copy-Item -LiteralPath $HelperSource -Destination $stagedHelper -Force
    if (-not [string]::IsNullOrWhiteSpace($CertificateThumbprint)) {
        $signTool = Find-SignTool
        foreach ($path in @($stagedPlugin, $stagedHelper)) {
            Invoke-Checked -FilePath $signTool -Arguments @(
                "sign", "/sha1", $CertificateThumbprint, "/fd", "SHA256",
                "/tr", $TimestampUrl, "/td", "SHA256", $path
            ) -WorkingDirectory $RepoRoot
        }
    }
    return [pscustomobject]@{
        Plugin = $stagedPlugin
        Helper = $stagedHelper
    }
}

function Stage-AiPlugin {
    param([Parameter(Mandatory = $true)][string]$PluginSource)

    $stagingDirectory = Join-Path $TargetRoot "package-runtime"
    New-Item -ItemType Directory -Path (Join-Path $stagingDirectory "lib") -Force | Out-Null
    $stagedPlugin = Join-Path $stagingDirectory "lib/shiyong-ai.dll"
    Copy-Item -LiteralPath $PluginSource -Destination $stagedPlugin -Force
    if (-not [string]::IsNullOrWhiteSpace($CertificateThumbprint)) {
        $signTool = Find-SignTool
        Invoke-Checked -FilePath $signTool -Arguments @(
            "sign", "/sha1", $CertificateThumbprint, "/fd", "SHA256",
            "/tr", $TimestampUrl, "/td", "SHA256", $stagedPlugin
        ) -WorkingDirectory $RepoRoot
    }
    return $stagedPlugin
}

function Write-Utf8NoBom {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Content
    )

    [System.IO.File]::WriteAllText($Path, $Content, [System.Text.UTF8Encoding]::new($false))
}

function New-PortableArchive {
    param(
        [Parameter(Mandatory = $true)][string]$Version,
        [Parameter(Mandatory = $true)][string]$LauncherPath,
        [Parameter(Mandatory = $true)][string]$RuntimePath,
        [Parameter(Mandatory = $true)][string]$AiPluginPath,
        [Parameter(Mandatory = $true)][string]$CapturePluginPath,
        [Parameter(Mandatory = $true)][string]$Ia2HelperPath
    )

    $stageRoot = Join-Path $ArtifactRoot ".stage"
    Reset-Directory -Path $stageRoot -AllowedParent $ArtifactRoot
    $packageName = "Shiyong-{0}-windows-x64-portable" -f $Version
    $packageRoot = Join-Path $stageRoot $packageName
    foreach ($directory in @("bin", "conf", "data", "lib", "resources/icons", "resources/legal")) {
        New-Item -ItemType Directory -Path (Join-Path $packageRoot $directory) -Force | Out-Null
    }

    Copy-Item -LiteralPath $LauncherPath -Destination (Join-Path $packageRoot "Shiyong.exe")
    Copy-Item -LiteralPath $RuntimePath -Destination (Join-Path $packageRoot "lib/shiyong-runtime.dll")
    Copy-Item -LiteralPath $AiPluginPath -Destination (Join-Path $packageRoot "lib/shiyong-ai.dll")
    Copy-Item -LiteralPath $CapturePluginPath -Destination (Join-Path $packageRoot "lib/shiyong-capture.dll")
    Copy-Item -LiteralPath $Ia2HelperPath -Destination (Join-Path $packageRoot "bin/shiyong-ia2-helper.exe")
    Copy-Item -LiteralPath (Join-Path $RepoRoot "packaging/windows/PORTABLE-README.txt") -Destination (Join-Path $packageRoot "README.txt")
    Copy-Item -LiteralPath (Join-Path $RepoRoot "packaging/windows/defaults.json") -Destination (Join-Path $packageRoot "conf/defaults.json")
    Copy-Item -LiteralPath (Join-Path $TauriRoot "icons/icon.ico") -Destination (Join-Path $packageRoot "resources/icons/shiyong.ico")
    Copy-Item -LiteralPath (Join-Path $RepoRoot "THIRD_PARTY_NOTICES.md") -Destination (Join-Path $packageRoot "resources/legal/THIRD_PARTY_NOTICES.md")
    Copy-Item -LiteralPath (Join-Path $RepoRoot "licenses") -Destination (Join-Path $packageRoot "resources/legal/licenses") -Recurse
    Write-Utf8NoBom -Path (Join-Path $packageRoot "portable.marker") -Content "Shiyong portable mode`n"

    $packagedRuntime = Join-Path $packageRoot "lib/shiyong-runtime.dll"
    $packagedAi = Join-Path $packageRoot "lib/shiyong-ai.dll"
    $packagedCapture = Join-Path $packageRoot "lib/shiyong-capture.dll"
    $packagedHelper = Join-Path $packageRoot "bin/shiyong-ia2-helper.exe"

    $files = Get-ChildItem -LiteralPath $packageRoot -Recurse -File |
        Sort-Object FullName |
        ForEach-Object {
            $relativePath = $_.FullName.Substring($packageRoot.Length).TrimStart('\', '/')
            [ordered]@{
                path = $relativePath.Replace('\', '/')
                size = $_.Length
                sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $_.FullName).Hash.ToLowerInvariant()
            }
        }
    $manifest = [ordered]@{
        schemaVersion = 2
        product = "Shiyong"
        version = $Version
        architecture = "x64"
        entryPoint = "Shiyong.exe"
        runtime = [ordered]@{
            library = "lib/shiyong-runtime.dll"
            webView2 = "system-evergreen"
            loading = "dynamic"
            abiVersion = 1
            size = (Get-Item -LiteralPath $packagedRuntime).Length
            sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $packagedRuntime).Hash.ToLowerInvariant()
        }
        featureModules = @(
            [ordered]@{
                name = "ai"
                library = "lib/shiyong-ai.dll"
                loading = "on-first-ai-operation"
                abiVersion = 1
                size = (Get-Item -LiteralPath $packagedAi).Length
                sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $packagedAi).Hash.ToLowerInvariant()
                missingBehavior = "local-capture-search-and-edit-remain-available"
            },
            [ordered]@{
                name = "windows-selection-capture"
                library = "lib/shiyong-capture.dll"
                loading = "when-selection-capture-is-enabled"
                abiVersion = 1
                helper = "bin/shiyong-ia2-helper.exe"
                size = (Get-Item -LiteralPath $packagedCapture).Length
                sha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $packagedCapture).Hash.ToLowerInvariant()
                helperSize = (Get-Item -LiteralPath $packagedHelper).Length
                helperSha256 = (Get-FileHash -Algorithm SHA256 -LiteralPath $packagedHelper).Hash.ToLowerInvariant()
                missingBehavior = "manual-entry-and-search-remain-available"
            }
        )
        storage = [ordered]@{
            mode = "portable"
            root = "data"
        }
        files = @($files)
    }
    Write-Utf8NoBom -Path (Join-Path $packageRoot "conf/release-manifest.json") -Content ($manifest | ConvertTo-Json -Depth 8)

    $archivePath = Join-Path $ArtifactRoot ("{0}.zip" -f $packageName)
    if (Test-Path -LiteralPath $archivePath) {
        Remove-Item -LiteralPath $archivePath -Force
    }
    Compress-Archive -LiteralPath $packageRoot -DestinationPath $archivePath -CompressionLevel Optimal
    Remove-Item -LiteralPath $stageRoot -Recurse -Force
    return $archivePath
}

foreach ($tool in @("cargo.exe", "rustc.exe", "node.exe", "npm.cmd")) {
    if ($null -eq (Get-Command $tool -ErrorAction SilentlyContinue)) {
        throw "Required release tool is unavailable: $tool"
    }
}

$nodeVersionText = (& node.exe -p "process.versions.node").Trim()
if ($LASTEXITCODE -ne 0 -or [Version]$nodeVersionText -lt [Version]"22.0.0") {
    throw "Windows releases require Node.js 22 or newer; found $nodeVersionText."
}
if ($ReuseFrontendDependencies -and $env:CI -eq "true") {
    throw "CI releases must use the isolated locked frontend build."
}

$releaseLockDirectory = Join-Path $RepoRoot "target"
New-Item -ItemType Directory -Path $releaseLockDirectory -Force | Out-Null
$releaseLockPath = Join-Path $releaseLockDirectory "windows-release.lock"
try {
    $ReleaseLockStream = [System.IO.File]::Open(
        $releaseLockPath,
        [System.IO.FileMode]::OpenOrCreate,
        [System.IO.FileAccess]::ReadWrite,
        [System.IO.FileShare]::None
    )
} catch {
    throw "Another Windows release is already running for this repository."
}

trap {
    $failure = $_
    Clear-ReleaseScratch
    if ($null -ne $ReleaseLockStream) {
        $ReleaseLockStream.Dispose()
    }
    throw $failure
}

$version = Read-ReleaseVersion
if (-not [string]::IsNullOrWhiteSpace($ExpectedVersion)) {
    $normalizedExpectedVersion = $ExpectedVersion.Trim().TrimStart('v')
    if ($version -ne $normalizedExpectedVersion) {
        throw "Release tag/version mismatch: expected $normalizedExpectedVersion, manifests contain $version"
    }
}
New-Item -ItemType Directory -Path $ArtifactRoot -Force | Out-Null
Get-ChildItem -LiteralPath $ArtifactRoot -File -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -match '^Shiyong-.*\.(zip|msi)$' -or $_.Name -eq 'SHA256SUMS.txt' } |
    Remove-Item -Force

if ($ReuseFrontendDependencies) {
    if (-not (Test-Path -LiteralPath (Join-Path $DesktopRoot "node_modules") -PathType Container)) {
        throw "-ReuseFrontendDependencies requires an existing node_modules directory."
    }
    Invoke-Checked -FilePath "npm.cmd" -Arguments @("ls", "--depth=0") -WorkingDirectory $DesktopRoot
    Invoke-Checked -FilePath "npm.cmd" -Arguments @("run", "build") -WorkingDirectory $DesktopRoot
} else {
    Build-FrontendIsolated
}
if (-not (Test-Path -LiteralPath $TauriCli -PathType Leaf)) {
    throw "The local Tauri CLI was not installed: $TauriCli"
}

if (-not $SkipChecks) {
    Invoke-Checked -FilePath "cargo.exe" -Arguments @("fmt", "--all", "--check") -WorkingDirectory $RepoRoot
    Invoke-Checked -FilePath "cargo.exe" -Arguments @("test", "--locked", "--workspace") -WorkingDirectory $RepoRoot
    Invoke-Checked -FilePath "cargo.exe" -Arguments @("clippy", "--locked", "--workspace", "--all-targets", "--", "-D", "warnings") -WorkingDirectory $RepoRoot
}

$requiresMsi = $Format -eq "All" -or $Format -eq "Msi"
$runtimePath = $null
$overridePath = Join-Path $TargetRoot "tauri.release.conf.json"
$override = [ordered]@{
    build = [ordered]@{
        beforeBuildCommand = ""
    }
}
$rustFlagsVariable = "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS"
$previousRustFlags = [Environment]::GetEnvironmentVariable($rustFlagsVariable, "Process")
$previousTauriConfig = [Environment]::GetEnvironmentVariable("TAURI_CONFIG", "Process")
$runtimeRustFlags = @($previousRustFlags, "-C target-feature=+crt-static") |
    Where-Object { -not [string]::IsNullOrWhiteSpace($_) }
[Environment]::SetEnvironmentVariable($rustFlagsVariable, ($runtimeRustFlags -join " "), "Process")
$tauriRootUri = [Uri]([System.IO.Path]::GetFullPath($TauriRoot).TrimEnd('\', '/') + [System.IO.Path]::DirectorySeparatorChar)
$frontendDistUri = [Uri]([System.IO.Path]::GetFullPath($FrontendDist))
$frontendDistForTauri = [Uri]::UnescapeDataString($tauriRootUri.MakeRelativeUri($frontendDistUri).ToString())
[Environment]::SetEnvironmentVariable(
    "TAURI_CONFIG",
    ([ordered]@{ build = [ordered]@{ frontendDist = $frontendDistForTauri } } | ConvertTo-Json -Compress),
    "Process"
)
try {
    Invoke-Checked -FilePath "cargo.exe" -Arguments @(
        "build", "--locked", "--release", "--target", $Target,
        "--target-dir", $RuntimeCargoTargetDir,
        "-p", "shiyong-desktop", "--lib", "--features", "custom-protocol"
    ) -WorkingDirectory $RepoRoot
    Invoke-Checked -FilePath "cargo.exe" -Arguments @(
        "build", "--locked", "--release", "--target", $Target,
        "--target-dir", $RuntimeCargoTargetDir,
        "-p", "shiyong-capture-plugin", "--lib", "--bin", "shiyong-ia2-helper"
    ) -WorkingDirectory $RepoRoot
    Invoke-Checked -FilePath "cargo.exe" -Arguments @(
        "build", "--locked", "--release", "--target", $Target,
        "--target-dir", $RuntimeCargoTargetDir,
        "-p", "shiyong-ai-plugin", "--lib"
    ) -WorkingDirectory $RepoRoot
} finally {
    [Environment]::SetEnvironmentVariable($rustFlagsVariable, $previousRustFlags, "Process")
    [Environment]::SetEnvironmentVariable("TAURI_CONFIG", $previousTauriConfig, "Process")
}
Invoke-Checked -FilePath "node.exe" -Arguments @(
    (Join-Path $RepoRoot "scripts/generate-third-party-licenses.mjs"),
    $Target,
    (Join-Path $RepoRoot "licenses/DEPENDENCY-LICENSES.txt"),
    $FrontendDependencyRoot
) -WorkingDirectory $RepoRoot
$runtimePath = Stage-RuntimeLibrary -Source (Find-RuntimeLibrary)
$captureComponents = Stage-CaptureComponents -PluginSource (Find-CapturePluginLibrary) -HelperSource (Find-Ia2Helper)
$aiPluginPath = Stage-AiPlugin -PluginSource (Find-AiPluginLibrary)
Assert-NoPrivateVcRuntimeDependency -Path $runtimePath
Assert-NoPrivateVcRuntimeDependency -Path $aiPluginPath
Assert-NoPrivateVcRuntimeDependency -Path $captureComponents.Plugin
Assert-NoPrivateVcRuntimeDependency -Path $captureComponents.Helper
Assert-CapturePluginExports -Path $captureComponents.Plugin
Assert-AiPluginExports -Path $aiPluginPath
Assert-AuthenticodeSignature -Path $runtimePath
Assert-AuthenticodeSignature -Path $aiPluginPath
Assert-AuthenticodeSignature -Path $captureComponents.Plugin
Assert-AuthenticodeSignature -Path $captureComponents.Helper
if ($requiresMsi) {
    $resourceKey = $runtimePath.Replace('\', '/')
    $aiResourceKey = $aiPluginPath.Replace('\', '/')
    $captureResourceKey = $captureComponents.Plugin.Replace('\', '/')
    $helperResourceKey = $captureComponents.Helper.Replace('\', '/')
    $override.bundle = [ordered]@{
        resources = [ordered]@{
            $resourceKey = "lib/shiyong-runtime.dll"
            $aiResourceKey = "lib/shiyong-ai.dll"
            $captureResourceKey = "lib/shiyong-capture.dll"
            $helperResourceKey = "bin/shiyong-ia2-helper.exe"
        }
    }
}
if (-not [string]::IsNullOrWhiteSpace($CertificateThumbprint)) {
    if (-not $override.Contains("bundle")) {
        $override["bundle"] = [ordered]@{}
    }
    $override.bundle.windows = [ordered]@{
        certificateThumbprint = $CertificateThumbprint
        digestAlgorithm = "sha256"
        timestampUrl = $TimestampUrl
    }
}
$useOverride = $requiresMsi -or -not [string]::IsNullOrWhiteSpace($CertificateThumbprint)
if ($useOverride) {
    Write-Utf8NoBom -Path $overridePath -Content ($override | ConvertTo-Json -Depth 8)
}

$buildStarted = [DateTime]::UtcNow
$bundleArguments = if ($Format -eq "Zip") { @("--no-bundle") } else { @("--bundles", "msi") }
$tauriArguments = @(
    "build", "--target", $Target
) + $bundleArguments
if ($useOverride) {
    $tauriArguments += @("--config", $overridePath)
}
$tauriArguments += @("--", "--bin", "shiyong-launcher")
try {
    Invoke-Checked -FilePath $TauriCli -Arguments $tauriArguments -WorkingDirectory $LauncherRoot
} finally {
    if (Test-Path -LiteralPath $overridePath) {
        Remove-Item -LiteralPath $overridePath -Force
    }
}

$launcherPath = Join-Path $TargetRoot "Shiyong.exe"
if (-not (Test-Path -LiteralPath $launcherPath -PathType Leaf)) {
    $launcherPath = Join-Path $TargetRoot "shiyong-launcher.exe"
}
if (-not (Test-Path -LiteralPath $launcherPath -PathType Leaf)) {
    throw "The release launcher was not produced: $launcherPath"
}
Assert-NoPrivateVcRuntimeDependency -Path $launcherPath
Assert-AuthenticodeSignature -Path $launcherPath
$artifacts = @()
if ($Format -eq "All" -or $Format -eq "Zip") {
    $artifacts += New-PortableArchive -Version $version -LauncherPath $launcherPath -RuntimePath $runtimePath -AiPluginPath $aiPluginPath -CapturePluginPath $captureComponents.Plugin -Ia2HelperPath $captureComponents.Helper
}

if ($Format -eq "All" -or $Format -eq "Msi") {
    $msi = Get-ChildItem -LiteralPath (Join-Path $TargetRoot "bundle/msi") -File -Filter "*.msi" -ErrorAction SilentlyContinue |
        Where-Object { $_.LastWriteTimeUtc -ge $buildStarted.AddSeconds(-2) } |
        Sort-Object LastWriteTimeUtc -Descending |
        Select-Object -First 1
    if ($null -eq $msi) {
        throw "No MSI created by the current build was found."
    }
    $publishedMsi = Join-Path $ArtifactRoot ("Shiyong-{0}-windows-x64.msi" -f $version)
    Copy-Item -LiteralPath $msi.FullName -Destination $publishedMsi -Force
    Invoke-Checked -FilePath "powershell.exe" -Arguments @(
        "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
        "-File", (Join-Path $RepoRoot "scripts/set-msi-per-user-defaults.ps1"),
        "-MsiPath", $publishedMsi
    ) -WorkingDirectory $RepoRoot
    if (-not [string]::IsNullOrWhiteSpace($CertificateThumbprint)) {
        $signTool = Find-SignTool
        Invoke-Checked -FilePath $signTool -Arguments @(
            "sign", "/sha1", $CertificateThumbprint, "/fd", "SHA256",
            "/tr", $TimestampUrl, "/td", "SHA256", $publishedMsi
        ) -WorkingDirectory $RepoRoot
    }
    Assert-AuthenticodeSignature -Path $publishedMsi
    $artifacts += $publishedMsi
}

$checksums = $artifacts |
    Sort-Object |
    ForEach-Object {
        $item = Get-Item -LiteralPath $_
        "{0}  {1}" -f (Get-FileHash -Algorithm SHA256 -LiteralPath $item.FullName).Hash.ToLowerInvariant(), $item.Name
    }
$checksumPath = Join-Path $ArtifactRoot "SHA256SUMS.txt"
Write-Utf8NoBom -Path $checksumPath -Content (($checksums -join "`n") + "`n")

Write-Host ""
Write-Host "Windows release $version completed:"
foreach ($artifact in $artifacts + $checksumPath) {
    $item = Get-Item -LiteralPath $artifact
    Write-Host ("  {0} ({1:N2} MiB)" -f $item.FullName, ($item.Length / 1MB))
}

Clear-ReleaseScratch
$ReleaseLockStream.Dispose()
