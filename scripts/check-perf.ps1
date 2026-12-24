[CmdletBinding()]
param(
    [string]$ReportPath = 'target\perf-report.json',
    [string]$BudgetPath = '.github\perf\budgets.json',
    [string]$BaselinePath = '.github\perf\baseline.json',
    [string]$SummaryPath
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$repo = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..')).Path
$invariant = [System.Globalization.CultureInfo]::InvariantCulture
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)

function Resolve-RepoPath {
    param([string]$Path)
    if ([System.IO.Path]::IsPathRooted($Path)) {
        return [System.IO.Path]::GetFullPath($Path)
    }
    return [System.IO.Path]::GetFullPath((Join-Path $repo $Path))
}

function Read-JsonFile {
    param(
        [string]$Path,
        [string]$Name
    )
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "$Name not found: $Path"
    }
    try {
        return Get-Content -LiteralPath $Path -Raw -Encoding UTF8 | ConvertFrom-Json
    } catch {
        throw "$Name is not valid JSON: $Path ($($_.Exception.Message))"
    }
}

function Get-JsonProperty {
    param(
        [object]$Record,
        [string]$Name,
        [string]$Context
    )
    if ($null -eq $Record) {
        throw "$Context is missing $Name"
    }
    $property = $Record.PSObject.Properties[$Name]
    if ($null -eq $property) {
        throw "$Context is missing $Name"
    }
    return $property.Value
}

function Test-Integer {
    param([object]$Value)
    return ($Value -is [int] -or $Value -is [long])
}

function Test-Number {
    param([object]$Value)
    return (
        $Value -is [int] -or
        $Value -is [long] -or
        $Value -is [double] -or
        $Value -is [decimal]
    )
}

function Get-MetricValue {
    param(
        [object]$Metrics,
        [string]$Name,
        [string]$Context
    )
    $value = Get-JsonProperty -Record $Metrics -Name $Name -Context $Context
    if (-not (Test-Number $value)) {
        throw "$Context metric $Name must be a number"
    }
    $number = [double]$value
    if ([double]::IsNaN($number) -or [double]::IsInfinity($number) -or $number -lt 0) {
        throw "$Context metric $Name must be a finite non-negative number"
    }
    return $number
}

function Get-SortedNames {
    param([object]$Record)
    return @($Record.PSObject.Properties | ForEach-Object { $_.Name } | Sort-Object)
}

function Assert-MetricNames {
    param(
        [object]$Metrics,
        [object]$Reference,
        [string]$Context
    )
    $expected = Get-SortedNames $Reference
    $actual = Get-SortedNames $Metrics
    if (($expected -join ',') -ne ($actual -join ',')) {
        throw "$Context metrics mismatch: expected [$($expected -join ', ')], got [$($actual -join ', ')]"
    }
}

function Assert-Fixtures {
    param(
        [object]$Expected,
        [object]$Actual,
        [string]$Context
    )
    $expectedNames = Get-SortedNames $Expected
    $actualNames = Get-SortedNames $Actual
    if (($expectedNames -join ',') -ne ($actualNames -join ',')) {
        throw "Fixture set mismatch in ${Context}: expected [$($expectedNames -join ', ')], got [$($actualNames -join ', ')]"
    }
    foreach ($name in $expectedNames) {
        $expectedValue = Get-JsonProperty -Record $Expected -Name $name -Context 'budget fixtures'
        $actualValue = Get-JsonProperty -Record $Actual -Name $name -Context "$Context fixtures"
        if (-not (Test-Integer $expectedValue) -or -not (Test-Integer $actualValue)) {
            throw "Fixture $name in $Context must be an integer"
        }
        if ([long]$actualValue -ne [long]$expectedValue) {
            throw "Fixture $name mismatch in ${Context}: expected $expectedValue, got $actualValue"
        }
    }
}

function Format-Ms {
    param([double]$Value)
    return $Value.ToString('0.###', $invariant)
}

$reportFile = Resolve-RepoPath $ReportPath
$budgetFile = Resolve-RepoPath $BudgetPath
$baselineFile = Resolve-RepoPath $BaselinePath

$report = Read-JsonFile -Path $reportFile -Name 'Performance report'
$budget = Read-JsonFile -Path $budgetFile -Name 'Performance budget'

$schema = Get-JsonProperty -Record $budget -Name 'schema' -Context 'budget'
if ($schema -ne 1) {
    throw "Unsupported performance budget schema: $schema"
}
$profile = Get-JsonProperty -Record $budget -Name 'profile' -Context 'budget'
$budgetFixtures = Get-JsonProperty -Record $budget -Name 'fixtures' -Context 'budget'
$budgetMetrics = Get-JsonProperty -Record $budget -Name 'metrics' -Context 'budget'

$reportSchema = Get-JsonProperty -Record $report -Name 'schema' -Context 'report'
if ($reportSchema -ne $schema) {
    throw "Report schema $reportSchema does not match budget schema $schema"
}
$reportProfile = Get-JsonProperty -Record $report -Name 'profile' -Context 'report'
if ($reportProfile -ne $profile) {
    throw "Report profile '$reportProfile' does not match budget profile '$profile'"
}
$reportFixtures = Get-JsonProperty -Record $report -Name 'fixtures' -Context 'report'
$reportMetrics = Get-JsonProperty -Record $report -Name 'metrics' -Context 'report'

Assert-Fixtures -Expected $budgetFixtures -Actual $reportFixtures -Context 'report'

foreach ($property in $reportMetrics.PSObject.Properties) {
    if ($null -eq $budgetMetrics.PSObject.Properties[$property.Name]) {
        throw "Report metric $($property.Name) has no budget; add it to $budgetFile"
    }
}

$baselineMetrics = $null
if (Test-Path -LiteralPath $baselineFile -PathType Leaf) {
    $baseline = Read-JsonFile -Path $baselineFile -Name 'Performance baseline'
    $baselineSchema = Get-JsonProperty -Record $baseline -Name 'schema' -Context 'baseline'
    if ($baselineSchema -ne $schema) {
        throw "Baseline schema $baselineSchema does not match budget schema $schema"
    }
    $baselineProfile = Get-JsonProperty -Record $baseline -Name 'profile' -Context 'baseline'
    if ($baselineProfile -ne $profile) {
        throw "Baseline profile '$baselineProfile' does not match budget profile '$profile'"
    }
    $baselineFixtures = Get-JsonProperty -Record $baseline -Name 'fixtures' -Context 'baseline'
    Assert-Fixtures -Expected $budgetFixtures -Actual $baselineFixtures -Context 'baseline'
    $baselineMetrics = Get-JsonProperty -Record $baseline -Name 'metrics' -Context 'baseline'
    Assert-MetricNames -Metrics $baselineMetrics -Reference $budgetMetrics -Context 'baseline'
} else {
    Write-Warning "Baseline not found: $baselineFile"
}

$rows = @()
$failures = @()
foreach ($property in $budgetMetrics.PSObject.Properties) {
    $name = $property.Name
    $budgetValue = Get-MetricValue -Metrics $budgetMetrics -Name $name -Context 'budget'
    if ($budgetValue -le 0) {
        throw "Budget for $name must be greater than zero"
    }
    $actualValue = Get-MetricValue -Metrics $reportMetrics -Name $name -Context 'report'
    $baselineValue = $null
    if ($null -ne $baselineMetrics) {
        $baselineValue = Get-MetricValue -Metrics $baselineMetrics -Name $name -Context 'baseline'
    }
    $withinBudget = $actualValue -le $budgetValue
    $rows += [pscustomobject]@{
        Name = $name
        Actual = $actualValue
        Baseline = $baselineValue
        Budget = $budgetValue
        WithinBudget = $withinBudget
    }
    if (-not $withinBudget) {
        $failures += "$name $(Format-Ms $actualValue) ms exceeds $(Format-Ms $budgetValue) ms"
    }
}

$header = "{0,-32} {1,12} {2,12} {3,12}  {4}" -f 'metric', 'actual ms', 'baseline ms', 'budget ms', 'status'
Write-Output $header
foreach ($row in $rows) {
    $baselineText = if ($null -eq $row.Baseline) { 'n/a' } else { Format-Ms $row.Baseline }
    $status = if ($row.WithinBudget) { 'ok' } else { 'OVER' }
    Write-Output ("{0,-32} {1,12} {2,12} {3,12}  {4}" -f $row.Name, (Format-Ms $row.Actual), $baselineText, (Format-Ms $row.Budget), $status)
}

if ($failures.Count -eq 0) {
    Write-Output "PASS: $($rows.Count) metrics within budget."
} else {
    Write-Output "FAIL: $($failures -join '; ')"
}

if ($SummaryPath) {
    $summaryFile = Resolve-RepoPath $SummaryPath
    $fixtureText = (@(
        $budgetFixtures.PSObject.Properties | ForEach-Object { "$($_.Name)=$($_.Value)" }
    ) -join ', ')
    $summaryLines = @(
        '## unis performance budget'
        ''
        "Profile ``$profile`` | fixtures: $fixtureText"
        ''
        '| Metric | Actual (ms) | Baseline (ms) | Budget (ms) | Status |'
        '| --- | ---: | ---: | ---: | --- |'
    )
    foreach ($row in $rows) {
        $baselineText = if ($null -eq $row.Baseline) { 'n/a' } else { Format-Ms $row.Baseline }
        $status = if ($row.WithinBudget) { 'pass' } else { 'OVER BUDGET' }
        $summaryLines += "| ``$($row.Name)`` | $(Format-Ms $row.Actual) | $baselineText | $(Format-Ms $row.Budget) | $status |"
    }
    $summaryLines += ''
    if ($failures.Count -eq 0) {
        $summaryLines += "**PASS** - $($rows.Count) metrics within budget."
    } else {
        $summaryLines += "**FAIL** - $($failures -join '; ')"
    }
    $directory = Split-Path -Parent $summaryFile
    if ($directory) {
        New-Item -ItemType Directory -Path $directory -Force | Out-Null
    }
    [System.IO.File]::AppendAllText($summaryFile, (($summaryLines -join "`n") + "`n"), $utf8NoBom)
}

if ($failures.Count -gt 0) {
    exit 1
}
exit 0
