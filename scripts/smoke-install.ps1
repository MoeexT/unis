[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$SetupPath,
    [string]$UpgradeSetupPath,
    [string]$PortablePath,
    [switch]$ValidateOnly
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ($env:UNIS_DISPOSABLE_MACHINE -ne '1' -and -not $ValidateOnly) {
    throw 'Set UNIS_DISPOSABLE_MACHINE=1 and run this smoke test only on a disposable machine or CI.'
}

$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{2FB128EA-E184-42FA-B787-C5F180EC001A}_is1'
$roamingRoot = Join-Path $env:APPDATA 'unis'
$localRoot = Join-Path $env:LOCALAPPDATA 'unis'
$defaultInstallDir = Join-Path $env:LOCALAPPDATA 'Programs\unis'
$settingsPath = Join-Path $roamingRoot 'settings.json'
$backupMarker = Join-Path $localRoot 'backups\smoke-marker\marker.txt'

function Resolve-InputFile {
    param(
        [string]$Path,
        [string]$Name
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "$Name not found: $Path"
    }
    return (Resolve-Path -LiteralPath $Path).Path
}

$setupPath = Resolve-InputFile -Path $SetupPath -Name 'Setup package'
$upgradeSetupPath = if ($UpgradeSetupPath) {
    Resolve-InputFile -Path $UpgradeSetupPath -Name 'Upgrade setup package'
} else {
    $setupPath
}
$portablePath = if ($PortablePath) {
    Resolve-InputFile -Path $PortablePath -Name 'Portable executable'
} else {
    $null
}

if ($ValidateOnly) {
    Write-Output "Smoke plan valid: setup=$setupPath upgrade=$upgradeSetupPath portable=$portablePath"
    exit 0
}

if (Test-Path -LiteralPath $uninstallKey) {
    throw 'This smoke test requires a machine without an existing unis installation.'
}
if (Test-Path -LiteralPath $defaultInstallDir) {
    throw "The default unis install directory already exists: $defaultInstallDir"
}
if (Test-Path -LiteralPath $roamingRoot) {
    throw "The unis roaming data directory already exists: $roamingRoot"
}
if (Test-Path -LiteralPath $localRoot) {
    throw "The unis local data directory already exists: $localRoot"
}

function Write-Utf8NoBom {
    param(
        [string]$Path,
        [string]$Value
    )
    $directory = Split-Path -Parent $Path
    if ($directory) {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    }
    $encoding = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Value, $encoding)
}

function Assert-File {
    param(
        [string]$Path,
        [string]$Description
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "$Description is missing: $Path"
    }
}

function Assert-Absent {
    param(
        [string]$Path,
        [string]$Description
    )
    if (Test-Path -LiteralPath $Path) {
        throw "$Description still exists: $Path"
    }
}

function Get-RequiredProperty {
    param(
        [object]$Record,
        [string]$Name
    )
    $property = $Record.PSObject.Properties[$Name]
    if ($null -eq $property -or [string]::IsNullOrWhiteSpace([string]$property.Value)) {
        throw "Uninstall entry is missing $Name"
    }
    return [string]$property.Value
}

function Get-UnisRecord {
    if (-not (Test-Path -LiteralPath $uninstallKey)) {
        throw "Uninstall entry is missing: $uninstallKey"
    }
    return Get-ItemProperty -LiteralPath $uninstallKey
}

function Resolve-CommandPath {
    param([string]$CommandLine)
    if ($CommandLine -match '^\s*"([^"]+)"') {
        return $Matches[1]
    }
    if ($CommandLine -match '^\s*(.+?\.exe)(?:\s|$)') {
        return $Matches[1]
    }
    throw "Unable to parse executable path from command line: $CommandLine"
}

function Get-PackageVersion {
    param([string]$Path)
    $name = Split-Path -Leaf $Path
    if ($name -match '^unis-(.+)-x64-setup\.exe$') {
        return $Matches[1]
    }
    return $null
}

function Assert-Version {
    param(
        [string]$PackagePath,
        [object]$Record
    )
    $expected = Get-PackageVersion -Path $PackagePath
    if ($null -eq $expected) {
        return
    }
    $actual = Get-RequiredProperty -Record $Record -Name 'DisplayVersion'
    if (-not $actual.StartsWith($expected, [System.StringComparison]::Ordinal)) {
        throw "Expected uninstall DisplayVersion $expected but found $actual"
    }
}

function Invoke-SilentProcess {
    param(
        [string]$FilePath,
        [string[]]$Arguments,
        [string]$Label
    )
    $process = Start-Process -FilePath $FilePath -ArgumentList $Arguments -Wait -PassThru -WindowStyle Hidden
    if ($process.ExitCode -ne 0) {
        throw "$Label failed with exit code $($process.ExitCode)"
    }
}

function Wait-Until {
    param(
        [scriptblock]$Condition,
        [int]$TimeoutSeconds,
        [string]$Description
    )
    $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
    while ([DateTime]::UtcNow -lt $deadline) {
        if (& $Condition) {
            return
        }
        Start-Sleep -Milliseconds 250
    }
    if (& $Condition) {
        return
    }
    throw "Timed out waiting for $Description"
}

function Invoke-UnisJson {
    param(
        [string]$Exe,
        [string[]]$Arguments,
        [string]$Label
    )
    $stdoutPath = [System.IO.Path]::GetTempFileName()
    $stderrPath = [System.IO.Path]::GetTempFileName()
    try {
        # Redirect explicitly so both the console shim and the GUI-subsystem
        # portable executable deliver their JSON output and exit code.
        $process = Start-Process -FilePath $Exe -ArgumentList $Arguments -Wait -PassThru -WindowStyle Hidden -RedirectStandardOutput $stdoutPath -RedirectStandardError $stderrPath
        if ($process.ExitCode -ne 0) {
            $errorText = ''
            if (Test-Path -LiteralPath $stderrPath) {
                $errorText = ((Get-Content -LiteralPath $stderrPath -Raw -ErrorAction SilentlyContinue) | Out-String).Trim()
            }
            throw "$Label failed with exit code $($process.ExitCode): $errorText"
        }
        $text = ((Get-Content -LiteralPath $stdoutPath -Raw -Encoding UTF8 -ErrorAction SilentlyContinue) | Out-String).Trim()
        if (-not $text) {
            throw "$Label returned no JSON output"
        }
        return $text | ConvertFrom-Json
    } finally {
        Remove-Item -LiteralPath $stdoutPath, $stderrPath -Force -ErrorAction SilentlyContinue
    }
}

$installed = $false
$sandbox = $null
$oldSandbox = $env:UNIS_SANDBOX_ROOT
try {
    Write-Output '[smoke] installing first package silently'
    Invoke-SilentProcess -FilePath $setupPath -Arguments @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') -Label 'Silent install'
    $installed = $true
    Wait-Until -Condition { Test-Path -LiteralPath $uninstallKey } -TimeoutSeconds 30 -Description 'uninstall entry after silent install'

    $record = Get-UnisRecord
    Assert-Version -PackagePath $setupPath -Record $record
    $displayName = Get-RequiredProperty -Record $record -Name 'DisplayName'
    if ($displayName -ne 'unis') {
        throw "Unexpected uninstall DisplayName: $displayName"
    }
    $uninstaller = Resolve-CommandPath -CommandLine (Get-RequiredProperty -Record $record -Name 'UninstallString')
    $installDir = Split-Path -Parent $uninstaller
    Assert-File -Path $uninstaller -Description 'Inno uninstaller'
    $unisExe = Join-Path $installDir 'unis.exe'
    $unisCli = Join-Path $installDir 'unis.com'
    Assert-File -Path $unisExe -Description 'Installed unis.exe'
    Assert-File -Path $unisCli -Description 'Installed CLI shim unis.com'
    Assert-File -Path (Join-Path $installDir 'LICENSE.txt') -Description 'Installed license'

    $installedDry = Invoke-UnisJson -Exe $unisCli -Arguments @('--uninstall', '--dry-run', '--json') -Label 'Installed dry-run'
    if (-not $installedDry.dry_run -or -not $installedDry.installed -or $installedDry.uninstaller_started) {
        throw 'Installed unis.exe did not report an installed self-uninstall plan'
    }

    Write-Output '[smoke] seeding settings, cache, logs, IPC, and a quarantine backup'
    Write-Utf8NoBom -Path $settingsPath -Value '{"theme":"dark"}'
    Write-Utf8NoBom -Path (Join-Path $localRoot 'cache\smoke.bin') -Value 'cache'
    Write-Utf8NoBom -Path (Join-Path $localRoot 'logs\smoke.log') -Value 'log'
    Write-Utf8NoBom -Path (Join-Path $localRoot 'ipc\smoke.json') -Value '{}'
    Write-Utf8NoBom -Path $backupMarker -Value 'backup'

    Write-Output '[smoke] installing replacement package over the first installation'
    $upgradeArguments = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART')
    if ($UpgradeSetupPath) {
        $upgradeArguments += '/NOREDIRECTIONGUARD'
    }
    Invoke-SilentProcess -FilePath $upgradeSetupPath -Arguments $upgradeArguments -Label 'Overwrite install'
    Wait-Until -Condition { Test-Path -LiteralPath (Join-Path $installDir 'unis.exe') } -TimeoutSeconds 30 -Description 'program files after overwrite install'

    $record = Get-UnisRecord
    Assert-Version -PackagePath $upgradeSetupPath -Record $record
    $upgradeUninstaller = Resolve-CommandPath -CommandLine (Get-RequiredProperty -Record $record -Name 'UninstallString')
    if ((Split-Path -Parent $upgradeUninstaller) -ne $installDir) {
        throw 'Overwrite install changed the installation directory'
    }
    Assert-File -Path $unisExe -Description 'unis.exe after overwrite install'
    Assert-File -Path $unisCli -Description 'unis.com after overwrite install'
    Assert-File -Path (Join-Path $installDir 'unins000.exe') -Description 'unins000.exe after overwrite install'
    if ([System.IO.File]::ReadAllText($settingsPath) -ne '{"theme":"dark"}') {
        throw 'Settings were not preserved by overwrite install'
    }
    if ([System.IO.File]::ReadAllText($backupMarker) -ne 'backup') {
        throw 'Quarantine backup was not preserved by overwrite install'
    }
    $upgradedDry = Invoke-UnisJson -Exe $unisCli -Arguments @('--uninstall', '--dry-run', '--json') -Label 'Upgraded dry-run'
    if (-not $upgradedDry.installed) {
        throw 'Upgraded unis.exe did not detect its Inno uninstaller'
    }

    Write-Output '[smoke] uninstalling silently'
    Invoke-SilentProcess -FilePath $upgradeUninstaller -Arguments @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') -Label 'Silent uninstall'
    Wait-Until -Condition {
        -not (Test-Path -LiteralPath $uninstallKey) -and
        -not (Test-Path -LiteralPath $unisExe) -and
        -not (Test-Path -LiteralPath (Join-Path $installDir 'unins000.exe'))
    } -TimeoutSeconds 90 -Description 'silent uninstall to remove the uninstall entry and program files'
    Wait-Until -Condition {
        -not (Test-Path -LiteralPath $settingsPath) -and
        -not (Test-Path -LiteralPath (Join-Path $localRoot 'cache')) -and
        -not (Test-Path -LiteralPath (Join-Path $localRoot 'logs')) -and
        -not (Test-Path -LiteralPath (Join-Path $localRoot 'ipc'))
    } -TimeoutSeconds 30 -Description 'the uninstall hook to clean unis-owned data'
    Assert-Absent -Path $settingsPath -Description 'Settings file'
    Assert-Absent -Path (Join-Path $localRoot 'cache') -Description 'Cache directory'
    Assert-Absent -Path (Join-Path $localRoot 'logs') -Description 'Logs directory'
    Assert-Absent -Path (Join-Path $localRoot 'ipc') -Description 'IPC directory'
    Assert-File -Path $backupMarker -Description 'Preserved quarantine backup'
    $installed = $false

    if ($portablePath) {
        Write-Output '[smoke] checking portable executable does not write an uninstall entry'
        $sandbox = Join-Path ([System.IO.Path]::GetTempPath()) ('unis-portable-smoke-' + [Guid]::NewGuid().ToString('N'))
        New-Item -ItemType Directory -Path $sandbox -Force | Out-Null
        $env:UNIS_SANDBOX_ROOT = $sandbox
        $portableDry = Invoke-UnisJson -Exe $portablePath -Arguments @('--uninstall', '--dry-run', '--json') -Label 'Portable dry-run'
        if (-not $portableDry.dry_run -or $portableDry.installed -or $portableDry.uninstaller_started) {
            throw 'Portable executable unexpectedly reported an installed uninstaller'
        }
        Assert-Absent -Path $uninstallKey -Description 'Uninstall entry after portable check'
    }

    Write-Output "SMOKE_OK first=$(Split-Path -Leaf $setupPath) second=$(Split-Path -Leaf $upgradeSetupPath)"
} finally {
    if (Test-Path -LiteralPath $uninstallKey) {
        try {
            $record = Get-UnisRecord
            $uninstaller = Resolve-CommandPath -CommandLine (Get-RequiredProperty -Record $record -Name 'UninstallString')
            if (Test-Path -LiteralPath $uninstaller -PathType Leaf) {
                Start-Process -FilePath $uninstaller -ArgumentList @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART') -Wait -WindowStyle Hidden | Out-Null
                Wait-Until -Condition { -not (Test-Path -LiteralPath $uninstallKey) } -TimeoutSeconds 60 -Description 'cleanup uninstall'
            }
        } catch {
            Write-Warning "Smoke cleanup could not remove the test installation: $($_.Exception.Message)"
        }
    }
    if ($installed) {
        Write-Warning 'Smoke test failed after installation started; inspect the disposable machine.'
    }
    if ($null -eq $oldSandbox) {
        Remove-Item Env:\UNIS_SANDBOX_ROOT -ErrorAction SilentlyContinue
    } else {
        $env:UNIS_SANDBOX_ROOT = $oldSandbox
    }
    if ($sandbox -and (Test-Path -LiteralPath $sandbox)) {
        Remove-Item -LiteralPath $sandbox -Recurse -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path -LiteralPath $roamingRoot) {
        Remove-Item -LiteralPath $roamingRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
    if (Test-Path -LiteralPath $localRoot) {
        Remove-Item -LiteralPath $localRoot -Recurse -Force -ErrorAction SilentlyContinue
    }
}
