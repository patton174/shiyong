[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$MsiPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

$resolvedPath = [System.IO.Path]::GetFullPath($MsiPath)
if (-not (Test-Path -LiteralPath $resolvedPath -PathType Leaf)) {
    throw "MSI does not exist: $resolvedPath"
}

function Invoke-MsiSql {
    param(
        [Parameter(Mandatory = $true)]$Database,
        [Parameter(Mandatory = $true)][string]$Sql
    )

    $view = $Database.OpenView($Sql)
    try {
        [void]$view.Execute()
    } finally {
        [void]$view.Close()
        [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($view)
    }
}

$installer = $null
$database = $null
try {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = $installer.OpenDatabase($resolvedPath, 1)
    Invoke-MsiSql -Database $database -Sql "UPDATE ``Property`` SET ``Value``='2' WHERE ``Property``='ALLUSERS'"
    Invoke-MsiSql -Database $database -Sql "DELETE FROM ``Property`` WHERE ``Property``='MSIINSTALLPERUSER'"
    Invoke-MsiSql -Database $database -Sql "INSERT INTO ``Property`` (``Property``, ``Value``) VALUES ('MSIINSTALLPERUSER', '1')"
    [void]$database.Commit()
} finally {
    if ($null -ne $database) {
        [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($database)
    }
    if ($null -ne $installer) {
        [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($installer)
    }
    [GC]::Collect()
    [GC]::WaitForPendingFinalizers()
}

Write-Host "MSI defaults set to current-user installation: $resolvedPath"
