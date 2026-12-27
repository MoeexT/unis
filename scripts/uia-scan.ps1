[CmdletBinding()]
param(
    [string]$UnisExe = 'target\release\unis.exe',
    [int]$TimeoutSeconds = 15
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$exePath = [System.IO.Path]::GetFullPath($UnisExe)
if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) {
    throw "unis executable not found: $exePath"
}

$sandbox = Join-Path $env:TEMP ("unis-uia-" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $sandbox -Force | Out-Null

$env:UNIS_SANDBOX_ROOT = $sandbox
$proc = Start-Process -FilePath $exePath -PassThru

try {
    $deadline = (Get-Date).AddSeconds($TimeoutSeconds)
    $root = $null
    while ((Get-Date) -lt $deadline) {
        if ($proc.HasExited) {
            throw "unis exited early with code $($proc.ExitCode) before exposing a UIA tree."
        }
        $cond = New-Object System.Windows.Automation.PropertyCondition(
            [System.Windows.Automation.AutomationElement]::ProcessIdProperty,
            $proc.Id
        )
        $root = [System.Windows.Automation.AutomationElement]::RootElement.FindFirst(
            [System.Windows.Automation.TreeScope]::Children,
            $cond
        )
        if ($null -ne $root) {
            break
        }
        Start-Sleep -Milliseconds 250
    }

    if ($null -eq $root) {
        throw "Timed out waiting for unis top-level UIA window."
    }

    $windowName = $root.Current.Name
    Write-Output "UIA Window found: '$windowName' (PID $($proc.Id))"
    if ([string]::IsNullOrWhiteSpace($windowName)) {
        throw "Top-level window has an empty UIA Name."
    }

    $allNodes = $root.FindAll(
        [System.Windows.Automation.TreeScope]::Descendants,
        [System.Windows.Automation.Condition]::TrueCondition
    )
    $interactiveCount = 0
    $unnamedButtons = 0
    for ($i = 0; $i -lt $allNodes.Count; $i++) {
        $el = $allNodes.Item($i)
        if ($el.Current.IsKeyboardFocusable) {
            $interactiveCount++
        }
        if ($el.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button) {
            if ([string]::IsNullOrWhiteSpace($el.Current.Name)) {
                $unnamedButtons++
            }
        }
    }

    Write-Output "UIA tree nodes: $($allNodes.Count) | keyboard-focusable: $interactiveCount | unnamed buttons: $unnamedButtons"
    if ($unnamedButtons -gt 0) {
        throw "UIA audit failed: found $unnamedButtons interactive button(s) without an accessible Name."
    }
    Write-Output "PASS: Windows UI Automation accessibility scan passed."
} finally {
    if (-not $proc.HasExited) {
        $null = $proc.CloseMainWindow()
        if (-not $proc.WaitForExit(3000)) {
            $proc.Kill()
        }
    }
    Remove-Item -LiteralPath $sandbox -Recurse -Force -ErrorAction SilentlyContinue
}
