[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Version,
    [Parameter(Mandatory = $true)]
    [string]$X64InstallerSha256,
    [string]$Arm64InstallerSha256,
    [string]$OutputDir = 'dist\winget'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($Version -notmatch '^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$') {
    throw "Invalid semantic version: $Version"
}

$manifestDir = Join-Path $OutputDir "manifests\m\MoeexT\unis\$Version"
New-Item -ItemType Directory -Path $manifestDir -Force | Out-Null
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

$versionYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.version.1.6.0.schema.json
PackageIdentifier: MoeexT.unis
PackageVersion: $Version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: 1.6.0
"@

$installers = @"
  - Architecture: x64
    InstallerUrl: https://github.com/MoeexT/unis/releases/download/v$Version/unis-$Version-x64-setup.exe
    InstallerSha256: $($X64InstallerSha256.ToUpperInvariant())
"@
if ($Arm64InstallerSha256) {
    $installers += @"

  - Architecture: arm64
    InstallerUrl: https://github.com/MoeexT/unis/releases/download/v$Version/unis-$Version-arm64-setup.exe
    InstallerSha256: $($Arm64InstallerSha256.ToUpperInvariant())
"@
}

$installerYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.installer.1.6.0.schema.json
PackageIdentifier: MoeexT.unis
PackageVersion: $Version
InstallerType: inno
Scope: user
UpgradeBehavior: install
Commands:
  - unis
Installers:
$installers
ManifestType: installer
ManifestVersion: 1.6.0
"@

$enLocaleYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.defaultLocale.1.6.0.schema.json
PackageIdentifier: MoeexT.unis
PackageVersion: $Version
PackageLocale: en-US
Publisher: unis contributors
PublisherUrl: https://github.com/MoeexT/unis
PublisherSupportUrl: https://github.com/MoeexT/unis/issues
PackageName: unis
PackageUrl: https://github.com/MoeexT/unis
License: AGPL-3.0-only
LicenseUrl: https://github.com/MoeexT/unis/blob/main/LICENSE
ShortDescription: Open-source Windows uninstall utility with leftover preview, quarantine backups, and CLI
Tags:
  - uninstaller
  - cleanup
  - windows
  - rust
ManifestType: defaultLocale
ManifestVersion: 1.6.0
"@

$zhLocaleYaml = @"
# yaml-language-server: `$schema=https://aka.ms/winget-manifest.locale.1.6.0.schema.json
PackageIdentifier: MoeexT.unis
PackageVersion: $Version
PackageLocale: zh-CN
Publisher: unis contributors
PackageName: unis
License: AGPL-3.0-only
ShortDescription: 开源 Windows 卸载工具，支持残留预览、隔离区备份与命令行
ManifestType: locale
ManifestVersion: 1.6.0
"@

[System.IO.File]::WriteAllText((Join-Path $manifestDir 'MoeexT.unis.yaml'), ($versionYaml + "`n"), $utf8NoBom)
[System.IO.File]::WriteAllText((Join-Path $manifestDir 'MoeexT.unis.installer.yaml'), ($installerYaml + "`n"), $utf8NoBom)
[System.IO.File]::WriteAllText((Join-Path $manifestDir 'MoeexT.unis.locale.en-US.yaml'), ($enLocaleYaml + "`n"), $utf8NoBom)
[System.IO.File]::WriteAllText((Join-Path $manifestDir 'MoeexT.unis.locale.zh-CN.yaml'), ($zhLocaleYaml + "`n"), $utf8NoBom)

Write-Output "Generated WinGet manifests in $manifestDir"
