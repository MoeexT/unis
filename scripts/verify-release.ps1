[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string]$Directory = 'dist',
    [switch]$SkipRunVersion
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($Version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$') {
    throw "Version must be semantic, for example 0.1.0 or 0.2.0-rc.1: $Version"
}

$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
if (-not [System.IO.Path]::IsPathRooted($Directory)) {
    $Directory = Join-Path $repo $Directory
}
if (-not (Test-Path -LiteralPath $Directory -PathType Container)) {
    throw "Release directory not found: $Directory"
}
$releaseDir = (Resolve-Path -LiteralPath $Directory).Path

$portableName = "unis-$Version-$Arch.exe"
$installerName = "unis-$Version-$Arch-setup.exe"
$symbolsName = "unis-$Version-$Arch-symbols.zip"
$expectedFiles = @($portableName, $installerName, 'LICENSE')
if (Test-Path -LiteralPath (Join-Path $releaseDir $symbolsName) -PathType Leaf) {
    $expectedFiles += $symbolsName
}

$requiredPaths = @(
    (Join-Path $releaseDir $portableName),
    (Join-Path $releaseDir $installerName),
    (Join-Path $releaseDir 'LICENSE'),
    (Join-Path $releaseDir 'SHA256SUMS.txt')
)
foreach ($path in $requiredPaths) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "Missing release artifact: $path"
    }
}

$lines = @(Get-Content -LiteralPath (Join-Path $releaseDir 'SHA256SUMS.txt') -Encoding UTF8 |
    Where-Object { $_.Trim() -ne '' })
if ($lines.Count -ne $expectedFiles.Count) {
    throw "SHA256SUMS.txt should list $($expectedFiles.Count) files but lists $($lines.Count)."
}

$listedHashes = @{}
foreach ($line in $lines) {
    $match = [regex]::Match($line, '^([0-9a-f]{64})  ([^\\/]+)$')
    if (-not $match.Success) {
        throw "Malformed SHA256SUMS.txt line: $line"
    }
    $hash = $match.Groups[1].Value
    $name = $match.Groups[2].Value
    if ($expectedFiles -notcontains $name) {
        throw "Unexpected file in SHA256SUMS.txt: $name"
    }
    if ($listedHashes.ContainsKey($name)) {
        throw "Duplicate entry in SHA256SUMS.txt: $name"
    }
    $actual = (Get-FileHash -LiteralPath (Join-Path $releaseDir $name) -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $hash) {
        throw "SHA-256 mismatch for ${name}: expected $hash, got $actual"
    }
    $listedHashes[$name] = $hash
}
foreach ($name in $expectedFiles) {
    if (-not $listedHashes.ContainsKey($name)) {
        throw "SHA256SUMS.txt is missing $name"
    }
}

if (-not $SkipRunVersion) {
    $portablePath = Join-Path $releaseDir $portableName
    $stdoutPath = [System.IO.Path]::GetTempFileName()
    $stderrPath = [System.IO.Path]::GetTempFileName()
    try {
        # The release executable uses the Windows GUI subsystem, so PowerShell's
        # call operator does not wait for it or capture its output. Redirect
        # explicitly and wait on the process handle instead.
        $process = Start-Process -FilePath $portablePath -ArgumentList @('--version') -Wait -PassThru -WindowStyle Hidden -RedirectStandardOutput $stdoutPath -RedirectStandardError $stderrPath
        if ($process.ExitCode -ne 0) {
            $errorText = ((Get-Content -LiteralPath $stderrPath -Raw -ErrorAction SilentlyContinue) | Out-String).Trim()
            throw "Portable executable --version failed with exit code $($process.ExitCode): $errorText"
        }
        $reportedVersion = ((Get-Content -LiteralPath $stdoutPath -Raw -Encoding UTF8 -ErrorAction SilentlyContinue) | Out-String).Trim()
    } finally {
        Remove-Item -LiteralPath $stdoutPath, $stderrPath -Force -ErrorAction SilentlyContinue
    }
    if ($reportedVersion -ne "unis $Version") {
        throw "Portable executable reports '$reportedVersion', expected 'unis $Version'."
    }
}

Write-Output "Verified release artifacts for unis $Version ($Arch)."
