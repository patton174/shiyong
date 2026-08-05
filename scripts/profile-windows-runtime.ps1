param(
    [int]$ProcessId = 0,
    [int]$Seconds = 8,
    [int]$IntervalMilliseconds = 500,
    [string]$Output = "work/performance/windows-runtime.json"
)

$ErrorActionPreference = "Stop"

if ($ProcessId -le 0) {
    $candidate = Get-Process -Name "Shiyong" -ErrorAction SilentlyContinue |
        Sort-Object StartTime -Descending |
        Select-Object -First 1
    if (-not $candidate) {
        throw "No running Shiyong process was found."
    }
    $ProcessId = $candidate.Id
}

$samples = [System.Collections.Generic.List[object]]::new()
$sampleCount = [Math]::Max(1, [Math]::Ceiling(($Seconds * 1000) / $IntervalMilliseconds))
$previousCpu = $null
$previousTime = $null

function Get-ProcessTreeIds {
    param([Parameter(Mandatory = $true)][int]$RootId)

    $rows = @(Get-CimInstance Win32_Process | Select-Object ProcessId, ParentProcessId)
    $ids = [System.Collections.Generic.HashSet[int]]::new()
    $queue = [System.Collections.Generic.Queue[int]]::new()
    $null = $ids.Add($RootId)
    $queue.Enqueue($RootId)
    while ($queue.Count -gt 0) {
        $parent = $queue.Dequeue()
        foreach ($row in $rows | Where-Object { $_.ParentProcessId -eq $parent }) {
            $child = [int]$row.ProcessId
            if ($ids.Add($child)) {
                $queue.Enqueue($child)
            }
        }
    }
    return @($ids)
}

for ($index = 0; $index -lt $sampleCount; $index++) {
    $process = Get-Process -Id $ProcessId -ErrorAction Stop
    $treeIds = Get-ProcessTreeIds -RootId $ProcessId
    $treeProcesses = @($treeIds | ForEach-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue })
    $now = Get-Date
    $cpuPercent = $null
    if ($null -ne $previousCpu -and $null -ne $previousTime) {
        $elapsed = ($now - $previousTime).TotalSeconds
        if ($elapsed -gt 0) {
            $cpuPercent = [Math]::Round(
                (($process.CPU - $previousCpu) / $elapsed / [Environment]::ProcessorCount) * 100,
                2
            )
        }
    }
    $samples.Add([pscustomobject]@{
        timestamp = $now.ToString("o")
        working_set_mib = [Math]::Round($process.WorkingSet64 / 1MB, 2)
        private_mib = [Math]::Round($process.PrivateMemorySize64 / 1MB, 2)
        process_tree_count = $treeProcesses.Count
        process_tree_working_set_mib = [Math]::Round((($treeProcesses.WorkingSet64 | Measure-Object -Sum).Sum) / 1MB, 2)
        process_tree_private_mib = [Math]::Round((($treeProcesses.PrivateMemorySize64 | Measure-Object -Sum).Sum) / 1MB, 2)
        cpu_percent = $cpuPercent
        handles = $process.HandleCount
        threads = $process.Threads.Count
        responding = $process.Responding
    })
    $previousCpu = $process.CPU
    $previousTime = $now
    if ($index + 1 -lt $sampleCount) {
        Start-Sleep -Milliseconds $IntervalMilliseconds
    }
}

$finalProcess = Get-Process -Id $ProcessId
$productModules = @($finalProcess.Modules |
    Where-Object { $_.ModuleName -like "shiyong-*.dll" -or $_.ModuleName -eq "Shiyong.exe" } |
    ForEach-Object {
        [pscustomobject]@{
            name = $_.ModuleName
            path = $_.FileName
            size_mib = [Math]::Round($_.ModuleMemorySize / 1MB, 2)
        }
    })

$summary = [pscustomobject]@{
    process_id = $ProcessId
    executable = $finalProcess.Path
    ai_module_loaded = @($productModules.name) -contains "shiyong-ai.dll"
    product_modules = $productModules
    duration_seconds = $Seconds
    sample_count = $samples.Count
    working_set_mib = [pscustomobject]@{
        min = [Math]::Round(($samples.working_set_mib | Measure-Object -Minimum).Minimum, 2)
        average = [Math]::Round(($samples.working_set_mib | Measure-Object -Average).Average, 2)
        max = [Math]::Round(($samples.working_set_mib | Measure-Object -Maximum).Maximum, 2)
    }
    private_mib = [pscustomobject]@{
        min = [Math]::Round(($samples.private_mib | Measure-Object -Minimum).Minimum, 2)
        average = [Math]::Round(($samples.private_mib | Measure-Object -Average).Average, 2)
        max = [Math]::Round(($samples.private_mib | Measure-Object -Maximum).Maximum, 2)
    }
    process_tree_working_set_mib = [pscustomobject]@{
        min = [Math]::Round(($samples.process_tree_working_set_mib | Measure-Object -Minimum).Minimum, 2)
        average = [Math]::Round(($samples.process_tree_working_set_mib | Measure-Object -Average).Average, 2)
        max = [Math]::Round(($samples.process_tree_working_set_mib | Measure-Object -Maximum).Maximum, 2)
    }
    process_tree_private_mib = [pscustomobject]@{
        min = [Math]::Round(($samples.process_tree_private_mib | Measure-Object -Minimum).Minimum, 2)
        average = [Math]::Round(($samples.process_tree_private_mib | Measure-Object -Average).Average, 2)
        max = [Math]::Round(($samples.process_tree_private_mib | Measure-Object -Maximum).Maximum, 2)
    }
    samples = $samples
}

$target = if ([System.IO.Path]::IsPathRooted($Output)) {
    [System.IO.Path]::GetFullPath($Output)
} else {
    [System.IO.Path]::GetFullPath((Join-Path $PWD $Output))
}
$directory = Split-Path -Parent $target
[System.IO.Directory]::CreateDirectory($directory) | Out-Null
$summary | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $target -Encoding UTF8
$summary | Select-Object process_id, duration_seconds, sample_count, ai_module_loaded, working_set_mib, private_mib, process_tree_working_set_mib, process_tree_private_mib | ConvertTo-Json -Depth 4
