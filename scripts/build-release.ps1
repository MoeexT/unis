[CmdletBinding()]
param(
    [string]$Version,
    [string]$Iscc,
    [string]$OutputDir,
    [switch]$SkipBuild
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
    & $cargo build --release --locked --manifest-path $manifestPath -p unis --bin unis -p unis-shim --bin unis-shim
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE."
    }
}

$sourceExe = Join-Path $repo 'target\release\unis.exe'
if (-not (Test-Path -LiteralPath $sourceExe -PathType Leaf)) {
    throw "Release executable is missing: $sourceExe"
}
$sourceShim = Join-Path $repo 'target\release\unis-shim.exe'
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

$portablePath = Join-Path $outDir "unis-$Version-x64.exe"
$installedLicensePath = Join-Path $outDir 'LICENSE'
Copy-Item -LiteralPath $sourceExe -Destination $portablePath -Force
Copy-Item -LiteralPath $licensePath -Destination $installedLicensePath -Force

$symbolsZipPath = $null
$sourcePdb = Join-Path $repo 'target\release\unis.pdb'
if (Test-Path -LiteralPath $sourcePdb -PathType Leaf) {
    $symbolsZipPath = Join-Path $outDir "unis-$Version-x64-symbols.zip"
    if (Test-Path -LiteralPath $symbolsZipPath) {
        Remove-Item -LiteralPath $symbolsZipPath -Force
    }
    Compress-Archive -LiteralPath $sourcePdb -DestinationPath $symbolsZipPath -CompressionLevel Optimal
}

& $Iscc `
    "/DAppVersion=$Version" `
    "/DVersionInfoVersion=$numericVersion" `
    "/DSourceExe=$sourceExe" `
    "/DSourceShim=$sourceShim" `
    "/DLicenseFile=$licensePath" `
    "/O$outDir" `
    $issPath
if ($LASTEXITCODE -ne 0) {
    throw "Inno Setup compilation failed with exit code $LASTEXITCODE."
}

$setupPath = Join-Path $outDir "unis-$Version-x64-setup.exe"
if (-not (Test-Path -LiteralPath $setupPath -PathType Leaf)) {
    throw "Installer output is missing: $setupPath"
}

$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$checksumTargets = @(
    (Split-Path -Leaf $portablePath),
    (Split-Path -Leaf $setupPath),
    'LICENSE'
)
if ($symbolsZipPath) {
    $checksumTargets += (Split-Path -Leaf $symbolsZipPath)
}
$checksumLines = foreach ($name in $checksumTargets) {
    $hash = (Get-FileHash -LiteralPath (Join-Path $outDir $name) -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name"
}
$checksumPath = Join-Path $outDir 'SHA256SUMS.txt'
[System.IO.File]::WriteAllText($checksumPath, (($checksumLines -join "`n") + "`n"), $utf8NoBom)

Write-Output "Portable: $portablePath"
Write-Output "Installer: $setupPath"
if ($symbolsZipPath) {
    Write-Output "Symbols: $symbolsZipPath"
}
Write-Output "Checksums: $checksumPath"
