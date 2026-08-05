[CmdletBinding()]
param(
    [string]$MsiPath = "",

    [string]$PreviousMsiPath = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$RepoRoot = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot ".."))
if ([string]::IsNullOrWhiteSpace($MsiPath)) {
    $installers = @(Get-ChildItem -LiteralPath (Join-Path $RepoRoot "artifacts/windows") -File -Filter "Shiyong-*-windows-x64.msi" -ErrorAction SilentlyContinue)
    if ($installers.Count -ne 1) {
        throw "Expected exactly one Windows MSI, found $($installers.Count)."
    }
    $MsiPath = $installers[0].FullName
} else {
    $MsiPath = if ([IO.Path]::IsPathRooted($MsiPath)) {
        [IO.Path]::GetFullPath($MsiPath)
    } else {
        [IO.Path]::GetFullPath((Join-Path $RepoRoot $MsiPath))
    }
}

if (-not [string]::IsNullOrWhiteSpace($PreviousMsiPath)) {
    $PreviousMsiPath = if ([IO.Path]::IsPathRooted($PreviousMsiPath)) {
        [IO.Path]::GetFullPath($PreviousMsiPath)
    } else {
        [IO.Path]::GetFullPath((Join-Path $RepoRoot $PreviousMsiPath))
    }
    if (-not (Test-Path -LiteralPath $PreviousMsiPath -PathType Leaf)) {
        throw "The previous Windows MSI does not exist: $PreviousMsiPath"
    }
}

$TempRoot = [IO.Path]::GetFullPath($env:TEMP).TrimEnd('\', '/') + [IO.Path]::DirectorySeparatorChar
$SmokeRoot = [IO.Path]::GetFullPath((Join-Path $env:TEMP ("shiyong-msi-smoke-{0}-{1}" -f $PID, [Guid]::NewGuid().ToString("N"))))
if (-not $SmokeRoot.StartsWith($TempRoot, [StringComparison]::OrdinalIgnoreCase)) {
    throw "Refusing to use an MSI smoke-test directory outside the system temp directory."
}

function Invoke-MsiExec {
    param([Parameter(Mandatory = $true)][string]$Arguments)

    $msiProcess = Start-Process -FilePath "msiexec.exe" -ArgumentList $Arguments -PassThru -Wait -WindowStyle Hidden
    if ($msiProcess.ExitCode -notin @(0, 3010)) {
        throw "msiexec failed with exit code $($msiProcess.ExitCode)."
    }
}

function Get-MsiProperty {
    param(
        [Parameter(Mandatory = $true)][string]$Path,
        [Parameter(Mandatory = $true)][string]$Name
    )

    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = $installer.OpenDatabase($Path, 0)
    $view = $database.OpenView("SELECT ``Value`` FROM ``Property`` WHERE ``Property``='$Name'")
    $record = $null
    try {
        [void]$view.Execute()
        $record = $view.Fetch()
        if ($null -eq $record) {
            throw "MSI property $Name is missing from $Path"
        }
        return [string]$record.StringData(1)
    } finally {
        [void]$view.Close()
        if ($null -ne $record) { [void][Runtime.InteropServices.Marshal]::ReleaseComObject($record) }
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($view)
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($database)
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($installer)
    }
}

function Test-MsiProductInstalled {
    param(
        [Parameter(Mandatory = $true)][string]$ProductCode,
        [Parameter(Mandatory = $true)][string]$UpgradeCode
    )

    foreach ($root in @(
        "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall",
        "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall",
        "HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall"
    )) {
        if (Test-Path -LiteralPath (Join-Path $root $ProductCode)) {
            return $true
        }
    }
    $installer = New-Object -ComObject WindowsInstaller.Installer
    try {
        return @($installer.RelatedProducts($UpgradeCode)).Count -gt 0
    } finally {
        [void][Runtime.InteropServices.Marshal]::ReleaseComObject($installer)
    }
}

$appProcess = $null
$installedMsiPath = $null
$installRoot = Join-Path $SmokeRoot "installed"
$upgradeSentinel = $null
$smokeSucceeded = $false
try {
    New-Item -ItemType Directory -Path $SmokeRoot | Out-Null
    $qaData = Join-Path $SmokeRoot "qa-data"
    $installLog = Join-Path $SmokeRoot "install.log"
    $currentVersion = [Version](Get-MsiProperty -Path $MsiPath -Name "ProductVersion")
    $productCode = Get-MsiProperty -Path $MsiPath -Name "ProductCode"
    $upgradeCode = Get-MsiProperty -Path $MsiPath -Name "UpgradeCode"
    if ((Get-MsiProperty -Path $MsiPath -Name "ALLUSERS") -ne "2" -or
        (Get-MsiProperty -Path $MsiPath -Name "MSIINSTALLPERUSER") -ne "1") {
        throw "The MSI is not configured for current-user installation."
    }

    if (-not [string]::IsNullOrWhiteSpace($PreviousMsiPath)) {
        $previousVersion = [Version](Get-MsiProperty -Path $PreviousMsiPath -Name "ProductVersion")
        if ($previousVersion -ge $currentVersion) {
            throw "The upgrade smoke test requires an older MSI: previous=$previousVersion current=$currentVersion"
        }
        $previousInstallLog = Join-Path $SmokeRoot "install-previous.log"
        $previousArguments = "/i `"$PreviousMsiPath`" /qn /norestart INSTALLDIR=`"$installRoot`" /L*v `"$previousInstallLog`""
        Invoke-MsiExec -Arguments $previousArguments
        $installedMsiPath = $PreviousMsiPath

        $upgradeDataDir = Join-Path $env:LOCALAPPDATA "com.shiyong.desktop/data"
        New-Item -ItemType Directory -Path $upgradeDataDir -Force | Out-Null
        $upgradeSentinel = Join-Path $upgradeDataDir ("msi-upgrade-{0}.marker" -f [Guid]::NewGuid().ToString("N"))
        [IO.File]::WriteAllText($upgradeSentinel, "preserve", [Text.UTF8Encoding]::new($false))
    }

    if (Test-MsiProductInstalled -ProductCode $productCode -UpgradeCode $upgradeCode) {
        if (-not [string]::IsNullOrWhiteSpace($PreviousMsiPath)) {
            throw "Cannot run an isolated upgrade test while product $productCode is already installed."
        }
        $administrativeRoot = Join-Path $SmokeRoot "administrative-image"
        $installArguments = "/a `"$MsiPath`" /qn /norestart TARGETDIR=`"$administrativeRoot`" /L*v `"$installLog`""
        Invoke-MsiExec -Arguments $installArguments
        $administrativeLauncher = Get-ChildItem -LiteralPath $administrativeRoot -Recurse -File -Filter "Shiyong.exe" |
            Select-Object -First 1
        if ($null -eq $administrativeLauncher) {
            throw "The MSI administrative image did not contain Shiyong.exe."
        }
        $installRoot = $administrativeLauncher.Directory.FullName
        Write-Host "The same product is already installed; validating an isolated administrative image."
    } else {
        $installArguments = "/i `"$MsiPath`" /qn /norestart INSTALLDIR=`"$installRoot`" /L*v `"$installLog`""
        Invoke-MsiExec -Arguments $installArguments
        $installedMsiPath = $MsiPath
    }

    $launcher = Join-Path $installRoot "Shiyong.exe"
    $runtime = Join-Path $installRoot "lib/shiyong-runtime.dll"
    $aiPlugin = Join-Path $installRoot "lib/shiyong-ai.dll"
    $capturePlugin = Join-Path $installRoot "lib/shiyong-capture.dll"
    $captureHelper = Join-Path $installRoot "bin/shiyong-ia2-helper.exe"
    if (-not (Test-Path -LiteralPath $launcher -PathType Leaf)) {
        throw "The MSI did not install Shiyong.exe into the requested directory."
    }
    if (-not (Test-Path -LiteralPath $runtime -PathType Leaf)) {
        throw "The MSI did not install lib/shiyong-runtime.dll."
    }
    if (-not (Test-Path -LiteralPath $aiPlugin -PathType Leaf)) {
        throw "The MSI did not install lib/shiyong-ai.dll."
    }
    if (-not (Test-Path -LiteralPath $capturePlugin -PathType Leaf)) {
        throw "The MSI did not install lib/shiyong-capture.dll."
    }
    if (-not (Test-Path -LiteralPath $captureHelper -PathType Leaf)) {
        throw "The MSI did not install bin/shiyong-ia2-helper.exe."
    }
    & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot "test-ai-module.ps1") -LibraryPath $aiPlugin
    if ($LASTEXITCODE -ne 0) {
        throw "The MSI-installed AI module contract self-test failed."
    }
    $installedVersion = [Version](Get-Item -LiteralPath $launcher).VersionInfo.ProductVersion
    if ($installedVersion -ne $currentVersion) {
        throw "The installed launcher version does not match the current MSI: installed=$installedVersion current=$currentVersion"
    }
    if ($null -ne $upgradeSentinel -and -not (Test-Path -LiteralPath $upgradeSentinel -PathType Leaf)) {
        throw "The MSI upgrade removed per-user application data."
    }

    $env:SHIYONG_VISUAL_QA = "1"
    $env:SHIYONG_VISUAL_QA_DATA_DIR = $qaData
    $env:SHIYONG_RELEASE_SMOKE = "1"
    $appProcess = Start-Process -FilePath $launcher -PassThru -WindowStyle Hidden
    $deadline = (Get-Date).AddSeconds(12)
    do {
        Start-Sleep -Milliseconds 250
        $appProcess.Refresh()
        if ($appProcess.HasExited) {
            throw "The MSI-installed launcher exited early with code $($appProcess.ExitCode)."
        }
    } while (-not (Test-Path -LiteralPath (Join-Path $qaData "frontend-ready.marker")) -and (Get-Date) -lt $deadline)

    if (-not (Test-Path -LiteralPath (Join-Path $qaData "frontend-ready.marker"))) {
        throw "The MSI-installed frontend did not mount and complete a Tauri IPC call."
    }
    $appProcess.Refresh()
    if (@($appProcess.Modules | ForEach-Object ModuleName) -contains "shiyong-ai.dll") {
        throw "The MSI-installed AI feature module loaded before the first AI operation."
    }
    Write-Host "Windows MSI install/start smoke test passed."
    $smokeSucceeded = $true
} finally {
    if ($null -ne $appProcess) {
        $appProcess.Refresh()
        if (-not $appProcess.HasExited) {
            Stop-Process -Id $appProcess.Id -Force
            $null = $appProcess.WaitForExit(5000)
        }
    }
    Remove-Item Env:SHIYONG_VISUAL_QA -ErrorAction SilentlyContinue
    Remove-Item Env:SHIYONG_VISUAL_QA_DATA_DIR -ErrorAction SilentlyContinue
    Remove-Item Env:SHIYONG_RELEASE_SMOKE -ErrorAction SilentlyContinue

    if ($null -ne $installedMsiPath) {
        $uninstallLog = Join-Path $SmokeRoot "uninstall.log"
        $uninstallArguments = "/x `"$installedMsiPath`" /qn /norestart /L*v `"$uninstallLog`""
        Invoke-MsiExec -Arguments $uninstallArguments
    }
    if ($null -ne $installedMsiPath -and (Test-Path -LiteralPath $installRoot)) {
        throw "MSI uninstall left the application install directory behind: $installRoot"
    }

    if ($smokeSucceeded -and (Test-Path -LiteralPath $SmokeRoot)) {
        for ($attempt = 1; $attempt -le 10; $attempt++) {
            try {
                Remove-Item -LiteralPath $SmokeRoot -Recurse -Force
                break
            } catch {
                if ($attempt -eq 10) {
                    Write-Warning "MSI smoke-test files could not be removed immediately: $SmokeRoot"
                    break
                }
                Start-Sleep -Milliseconds 200
            }
        }
    } elseif (Test-Path -LiteralPath $SmokeRoot) {
        Write-Warning "MSI smoke-test logs were preserved after failure: $SmokeRoot"
    }
    if ($null -ne $upgradeSentinel -and (Test-Path -LiteralPath $upgradeSentinel -PathType Leaf)) {
        Remove-Item -LiteralPath $upgradeSentinel -Force
    }
}
