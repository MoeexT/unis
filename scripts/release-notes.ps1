[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [Parameter(Mandatory = $true)]
    [string]$OutputPath,
    [string]$ChangelogPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path

function Resolve-RepoPath {
    param([string]$Path)
    if ([System.IO.Path]::IsPathRooted($Path)) {
        return [System.IO.Path]::GetFullPath($Path)
    }
    return [System.IO.Path]::GetFullPath((Join-Path $repo $Path))
}

if (-not $ChangelogPath) {
    $ChangelogPath = Join-Path $repo 'CHANGELOG.md'
} else {
    $ChangelogPath = Resolve-RepoPath $ChangelogPath
}
$outputFile = Resolve-RepoPath $OutputPath

if (-not (Test-Path -LiteralPath $ChangelogPath -PathType Leaf)) {
    throw "Changelog not found: $ChangelogPath"
}

$changelog = Get-Content -LiteralPath $ChangelogPath -Raw -Encoding UTF8
$pattern = '(?ms)^## \[' + [regex]::Escape($Version) + '\][^\r\n]*\r?\n(.*?)(?=^## \[|\z)'
$match = [regex]::Match($changelog, $pattern)
if (-not $match.Success) {
    throw "CHANGELOG.md has no section for version $Version."
}
$section = $match.Groups[1].Value.Trim()
if ([string]::IsNullOrWhiteSpace($section)) {
    throw "CHANGELOG.md section for version $Version is empty."
}

$template = @'
{{SECTION}}

## Downloads

- `unis-{{VERSION}}-x64.exe` - portable executable for x64 Windows; no installation required.
- `unis-{{VERSION}}-x64-setup.exe` - Inno Setup installer for x64 Windows.
- `unis-{{VERSION}}-arm64.exe` - portable executable for Windows on ARM64; no installation required.
- `unis-{{VERSION}}-arm64-setup.exe` - Inno Setup installer for Windows on ARM64.
- `unis-{{VERSION}}-x64-symbols.zip` and `unis-{{VERSION}}-arm64-symbols.zip` - debug symbols for crash reports.
- `LICENSE` - GNU Affero General Public License v3.0 only.
- `SHA256SUMS.txt` - SHA-256 hashes for every executable, installer, symbols archive, and `LICENSE`.

## Verification

Download every file listed in `SHA256SUMS.txt` into one folder and check the checksums before running:

```powershell
$expected = Get-Content .\SHA256SUMS.txt
foreach ($line in $expected) {
    $hash, $name = $line -split '  ', 2
    $actual = (Get-FileHash -Algorithm SHA256 $name).Hash.ToLowerInvariant()
    if ($actual -ne $hash) { throw "Checksum mismatch: $name" }
}
```

The installer is not code-signed yet, so Windows SmartScreen may warn on first launch. Compare every hash with `SHA256SUMS.txt` before running the installer or portable executable.
'@

$notes = $template.Replace('{{VERSION}}', $Version).Replace('{{SECTION}}', $section)
$directory = Split-Path -Parent $outputFile
if ($directory) {
    New-Item -ItemType Directory -Path $directory -Force | Out-Null
}
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($outputFile, ($notes.TrimEnd() + "`n"), $utf8NoBom)
Write-Output "Release notes: $outputFile"
