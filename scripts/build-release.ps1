[CmdletBinding()]
param(
    [string]$Version,
    [ValidateSet('x64', 'arm64')]
    [string]$Arch = 'x64',
    [string]$Iscc,
    [string]$OutputDir,
    [switch]$SkipBuild,
    [switch]$SkipInstaller
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$manifestPath = Join-Path $repo 'Cargo.toml'
$licensePath = Join-Path $repo 'LICENSE'
$issPath = Join-Path $repo 'installer\unis.iss'

if (-not $Version) {
    $manifest = Get-Content -LiteralPath $manifestPath -Raw
    $match = [regex]::Match(
        $manifest,
        '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"'
    )
    if (-not $match.Success) {
        throw 'Unable to read the workspace version from Cargo.toml.'
    }
    $Version = $match.Groups[1].Value
}
if ($Version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$') {
    throw "Version must be semantic, for example 0.1.0 or 0.2.0-rc.1: $Version"
}
$numericVersion = ([regex]::Match($Version, '^\d+\.\d+\.\d+')).Value
$targetTriple = if ($Arch -eq 'arm64') { 'aarch64-pc-windows-msvc' } else { 'x86_64-pc-windows-msvc' }

if (-not $SkipBuild) {
    $cargoCommand = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($cargoCommand) {
        $cargo = $cargoCommand.Source
    } else {
        $cargoFallback = Join-Path ([Environment]::GetFolderPath('UserProfile')) '.cargo\bin\cargo.exe'
        if (-not (Test-Path -LiteralPath $cargoFallback -PathType Leaf)) {
            throw 'cargo.exe was not found on PATH or under %USERPROFILE%\.cargo\bin.'
        }
        $cargo = $cargoFallback
    }
    $buildArgs = @('build', '--release', '--locked', '--manifest-path', $manifestPath, '-p', 'unis', '--bin', 'unis', '-p', 'unis-shim', '--bin', 'unis-shim')
    if ($Arch -eq 'arm64') {
        $buildArgs += @('--target', $targetTriple)
    }
    & $cargo @buildArgs
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE."
    }
}

$targetDir = if ($Arch -eq 'arm64') {
    Join-Path $repo "target\$targetTriple\release"
} else {
    Join-Path $repo 'target\release'
}

$sourceExe = Join-Path $targetDir 'unis.exe'
if (-not (Test-Path -LiteralPath $sourceExe -PathType Leaf)) {
    throw "Release executable is missing: $sourceExe"
}
$sourceShim = Join-Path $targetDir 'unis-shim.exe'
if (-not (Test-Path -LiteralPath $sourceShim -PathType Leaf)) {
    throw "Release CLI shim executable is missing: $sourceShim"
}

if (-not $OutputDir) {
    $OutputDir = Join-Path $repo 'dist'
} elseif (-not [System.IO.Path]::IsPathRooted($OutputDir)) {
    $OutputDir = Join-Path $repo $OutputDir
}
$outDir = [System.IO.Path]::GetFullPath($OutputDir)
New-Item -ItemType Directory -Path $outDir -Force | Out-Null

$portableName = "unis-$Version-$Arch.exe"
$portableAlias = "unis-$Arch.exe"
$portablePath = Join-Path $outDir $portableName
$portableAliasPath = Join-Path $outDir $portableAlias
$installedLicensePath = Join-Path $outDir 'LICENSE'

Copy-Item -LiteralPath $sourceExe -Destination $portablePath -Force
Copy-Item -LiteralPath $sourceExe -Destination $portableAliasPath -Force
Copy-Item -LiteralPath $licensePath -Destination $installedLicensePath -Force

$symbolsZipPath = $null
$sourcePdb = Join-Path $targetDir 'unis.pdb'
if (Test-Path -LiteralPath $sourcePdb -PathType Leaf) {
    $symbolsZipPath = Join-Path $outDir "unis-$Version-$Arch-symbols.zip"
    if (Test-Path -LiteralPath $symbolsZipPath) {
        Remove-Item -LiteralPath $symbolsZipPath -Force
    }
    Compress-Archive -LiteralPath $sourcePdb -DestinationPath $symbolsZipPath -CompressionLevel Optimal
}

$setupPath = $null
$setupAliasPath = $null
if (-not $SkipInstaller) {
    if (-not $Iscc) {
        $candidates = @()
        $localAppData = [Environment]::GetFolderPath('LocalApplicationData')
        if ($localAppData) {
            $candidates += Join-Path $localAppData 'Programs\Inno Setup 6\ISCC.exe'
        }
        $programFiles = [Environment]::GetFolderPath('ProgramFiles')
        if ($programFiles) {
            $candidates += Join-Path $programFiles 'Inno Setup 6\ISCC.exe'
        }
        $programFilesX86 = [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
        if ($programFilesX86) {
            $candidates += Join-Path $programFilesX86 'Inno Setup 6\ISCC.exe'
        }
        $isccCommand = Get-Command ISCC.exe -ErrorAction SilentlyContinue
        if ($isccCommand) {
            $candidates += $isccCommand.Source
        }
        $Iscc = $candidates | Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } | Select-Object -First 1
        if (-not $Iscc) {
            throw 'ISCC.exe (Inno Setup 6.7.4 or later) was not found. Pass -Iscc <path>.'
        }
    }

    & $Iscc `
        "/DAppVersion=$Version" `
        "/DVersionInfoVersion=$numericVersion" `
        "/DArch=$Arch" `
        "/DSourceExe=$sourceExe" `
        "/DSourceShim=$sourceShim" `
        "/DLicenseFile=$licensePath" `
        "/O$outDir" `
        $issPath
    if ($LASTEXITCODE -ne 0) {
        throw "Inno Setup compilation failed with exit code $LASTEXITCODE."
    }

    $setupName = "unis-$Version-$Arch-setup.exe"
    $setupPath = Join-Path $outDir $setupName
    if (-not (Test-Path -LiteralPath $setupPath -PathType Leaf)) {
        throw "Installer output is missing: $setupPath"
    }
    $setupAliasPath = Join-Path $outDir "unis-$Arch-setup.exe"
    Copy-Item -LiteralPath $setupPath -Destination $setupAliasPath -Force
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$checksumTargets = @($portableName)
if ($setupPath) {
    $checksumTargets += (Split-Path -Leaf $setupPath)
}
$checksumTargets += 'LICENSE'
if ($symbolsZipPath) {
    $checksumTargets += (Split-Path -Leaf $symbolsZipPath)
}
$checksumLines = foreach ($name in $checksumTargets) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $outDir $name) -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name"
}
$checksumPath = Join-Path $outDir 'SHA256SUMS.txt'
[System.IO.File]::WriteAllText($checksumPath, (($checksumLines -join "`n") + "`n"), $utf8NoBom)

# Emit a per-arch manifest fragment compatible with unis_core::UpdateManifest.
$channel = if ($Version -match '-nightly') { 'nightly' } elseif ($Version -match '-') { 'rc' } else { 'stable' }
$manifestFileName = if ($channel -eq 'stable') { 'latest.json' } else { "$channel.json" }
$assets = @()
$portableHash = (Get-FileHash -LiteralPath $portablePath -Algorithm SHA256).Hash.ToLowerInvariant()
$assets += [ordered]@{
    arch = $Arch
    kind = 'portable'
    file_name = $portableName
    download_url = "https://github.com/MoeexT/unis/releases/download/v$Version/$portableName"
    sha256 = $portableHash
    size_bytes = (Get-Item -LiteralPath $portablePath).Length
}
if ($setupPath) {
    $setupLeaf = Split-Path -Leaf $setupPath
    $setupHash = (Get-FileHash -LiteralPath $setupPath -Algorithm SHA256).Hash.ToLowerInvariant()
    $assets += [ordered]@{
        arch = $Arch
        kind = 'installer'
        file_name = $setupLeaf
        download_url = "https://github.com/MoeexT/unis/releases/download/v$Version/$setupLeaf"
        sha256 = $setupHash
        size_bytes = (Get-Item -LiteralPath $setupPath).Length
    }
}
$notesText = "Release unis $Version ($Arch)."
$sha256Provider = [System.Security.Cryptography.SHA256]::Create()
$notesHash = ([System.BitConverter]::ToString($sha256Provider.ComputeHash($utf8NoBom.GetBytes($notesText))) -replace '-', '').ToLowerInvariant()
$channelManifest = [ordered]@{
    schema_version = 1
    channel = $channel
    version = $Version
    published_at = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ')
    release_notes = $notesText
    release_notes_sha256 = $notesHash
    assets = $assets
}
$channelManifestPath = Join-Path $outDir $manifestFileName
[System.IO.File]::WriteAllText($channelManifestPath, (($channelManifest | ConvertTo-Json -Depth 6) + "`n"), $utf8NoBom)

Write-Output "Portable: $portablePath"
if ($setupPath) {
    Write-Output "Installer: $setupPath"
}
if ($symbolsZipPath) {
    Write-Output "Symbols: $symbolsZipPath"
}
Write-Output "Manifest: $channelManifestPath"
Write-Output "Checksums: $checksumPath"
