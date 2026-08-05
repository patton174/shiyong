[CmdletBinding()]
param(
    [string]$Repository = $env:GITHUB_REPOSITORY,
    [int]$PullRequestNumber = 0,
    [string]$Token = $env:GITHUB_TOKEN
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

if ([string]::IsNullOrWhiteSpace($Repository)) {
    throw "Repository is required."
}
if ($PullRequestNumber -le 0) {
    throw "PullRequestNumber must be a positive integer."
}
if ([string]::IsNullOrWhiteSpace($Token)) {
    throw "A read-only GitHub token is required."
}

$headers = @{
    Accept = "application/vnd.github+json"
    Authorization = "Bearer $Token"
    "X-GitHub-Api-Version" = "2022-11-28"
    "User-Agent" = "shiyong-ai-review"
}

function Get-PullRequestFiles {
    param(
        [string]$Repo,
        [int]$Number
    )

    $files = [System.Collections.Generic.List[object]]::new()
    $page = 1
    do {
        $uri = "https://api.github.com/repos/$Repo/pulls/$Number/files?per_page=100&page=$page"
        try {
            $batch = @(Invoke-RestMethod -Method Get -Uri $uri -Headers $headers)
        } catch {
            throw "Unable to read pull request metadata from GitHub (page $page)."
        }
        foreach ($file in $batch) {
            $files.Add($file)
        }
        $page++
    } while ($batch.Count -eq 100)

    return @($files)
}

function Get-AddedLines {
    param([AllowNull()][string]$Patch)

    if ([string]::IsNullOrWhiteSpace($Patch)) {
        return @()
    }
    return @(
        ($Patch -split "`r?`n") |
            Where-Object { $_.StartsWith("+") -and -not $_.StartsWith("+++") } |
            ForEach-Object { $_.Substring(1) }
    )
}

function Add-Finding {
    param(
        [System.Collections.Generic.List[string]]$Findings,
        [string]$Rule,
        [string]$Path
    )

    $finding = "[$Rule] $Path"
    if (-not $Findings.Contains($finding)) {
        $Findings.Add($finding)
    }
}

$findings = [System.Collections.Generic.List[string]]::new()
$files = Get-PullRequestFiles -Repo $Repository -Number $PullRequestNumber

# Keep generated build output, local data, credentials, and private signing material
# out of source control. File names are safe to report; file contents are never logged.
$blockedPathPattern = [regex]::new(
    '^(?:artifacts|target|work|outputs|node_modules|\.impeccable)(?:[/\\]|$)|(?:^|[/\\])(?:__pycache__)(?:[/\\]|$)',
    [System.Text.RegularExpressions.RegexOptions]::IgnoreCase
)
$credentialPathPattern = [regex]::new(
    '(?:^|[/\\])(?:\.env(?:\.[^/\\]+)?|[^/\\]+\.(?:pfx|p12|pem|key|cer))$',
    [System.Text.RegularExpressions.RegexOptions]::IgnoreCase
)
$secretPatterns = @(
    [regex]::new('(?:sk-[A-Za-z0-9]{20,}|ghp_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})'),
    [regex]::new('AIza[0-9A-Za-z_-]{30,}'),
    [regex]::new('xox[baprs]-[0-9A-Za-z-]{20,}'),
    [regex]::new('-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----'),
    [regex]::new('(?i)\b(?:OPENAI_API_KEY|ANTHROPIC_API_KEY|GEMINI_API_KEY|WINDOWS_CERTIFICATE_PASSWORD)\s*[:=]\s*[^\s$]{8,}')
)
$sensitiveLogPattern = [regex]::new(
    '(?i)(?:println!|eprintln!|console\.log|Write-Host|tracing::(?:trace|debug|info|warn|error)!)\s*.*(?:original_text|content_text|clipboard|request[_-]?body|api[_-]?key|secret)'
)
$originalMutationPatterns = @(
    [regex]::new('(?i)\b(?:note|existing|stored|current)\s*\.\s*original_text\s*='),
    [regex]::new('(?i)\b(?:UPDATE\s+notes?|SET)\s+[^\r\n]*\boriginal_text\s*='),
    [regex]::new('(?i)\binput\s*\.\s*original_text\s*=')
)

foreach ($file in $files) {
    $path = [string]$file.filename
    $status = [string]$file.status

    if ($blockedPathPattern.IsMatch($path)) {
        Add-Finding -Findings $findings -Rule "generated-output" -Path $path
    }
    if ($credentialPathPattern.IsMatch($path) -and $path -notmatch '(?i)(?:^|[/\\])\.env\.example$') {
        Add-Finding -Findings $findings -Rule "credential-file" -Path $path
    }

    $patch = $null
    if ($null -ne $file.PSObject.Properties['patch']) {
        $patch = [string]$file.patch
    }
    $addedLines = Get-AddedLines -Patch $patch
    if ($status -eq "removed" -or $addedLines.Count -eq 0) {
        continue
    }

    foreach ($line in $addedLines) {
        foreach ($pattern in $secretPatterns) {
            if ($pattern.IsMatch($line)) {
                Add-Finding -Findings $findings -Rule "secret-pattern" -Path $path
                break
            }
        }
        foreach ($pattern in $originalMutationPatterns) {
            if ($pattern.IsMatch($line)) {
                Add-Finding -Findings $findings -Rule "original-text-mutation" -Path $path
                break
            }
        }
        if ($path -notmatch '(?i)^scripts[/\\]ai-review\.ps1$' -and $sensitiveLogPattern.IsMatch($line)) {
            Add-Finding -Findings $findings -Rule "sensitive-log" -Path $path
        }
    }

    if ($path -like ".github/workflows/*.yml" -or $path -like ".github/workflows/*.yaml") {
        $workflowPatch = $addedLines -join "`n"
        $usesTarget = $workflowPatch -match '(?im)^\s*pull_request_target\s*:'
        if ($usesTarget) {
            if ($workflowPatch -match '(?im)^\s*permissions\s*:\s*$' -and
                $workflowPatch -match '(?im)^\s*(?:contents|pull-requests|actions)\s*:\s*(?:write|read-write)\s*$') {
                Add-Finding -Findings $findings -Rule "target-write-permission" -Path $path
            }
            if ($workflowPatch -match '(?im)^\s*uses:\s*actions/checkout@' -and
                $workflowPatch -notmatch '(?im)^\s*ref:\s*\$\{\{\s*github\.event\.pull_request\.base\.sha\s*\}\}\s*$') {
                Add-Finding -Findings $findings -Rule "target-untrusted-checkout" -Path $path
            }
        }
    }
}

if ($findings.Count -gt 0) {
    Write-Host "AI review failed: $($findings.Count) policy finding(s)."
    foreach ($finding in $findings) {
        # Deliberately emit only a rule identifier and path, never patch or note data.
        Write-Output "::error title=AI review::$finding"
    }
    exit 1
}

Write-Host "AI review passed: $($files.Count) changed file(s) checked by deterministic policy rules."
exit 0
