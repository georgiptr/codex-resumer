# Quality check: formatting, strict Clippy, tests and the core coverage gate.
# Needs no desktop session; every test uses synthetic data.
param([switch]$Offline)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
# Core = platform-independent logic. automation.rs (UI Automation adapter),
# ui.rs (Win32 shell) and main.rs are adapters, reported separately.
$coreFiles = @('cli.rs', 'domain.rs', 'engine.rs', 'storage.rs')
$minimumCore = 95.0
$extra = @('--locked')
# Test bodies live in src/tests/ and are excluded from the denominator.
$ignore = @('--ignore-filename-regex', '[\\/]src[\\/]tests[\\/]')
if ($Offline) { $extra += '--offline' }

function Invoke-Step([string]$Name, [string[]]$Arguments) {
    & cargo @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$Name failed" }
}

Push-Location -LiteralPath $root
try {
    Invoke-Step 'Formatting check' @('fmt', '--check')
    Invoke-Step 'Clippy' (@('clippy', '--all-targets') + $extra + @('--', '-D', 'warnings'))
    # cargo-llvm-cov runs the tests with coverage instrumentation.
    $report = Join-Path $root 'target\coverage.json'
    Invoke-Step 'Tests with coverage' (@('llvm-cov', '--json', '--summary-only', '--output-path', $report) + $ignore + $extra)
    $files = (Get-Content -LiteralPath $report -Raw | ConvertFrom-Json).data[0].files
    $covered = 0; $total = 0
    foreach ($file in $files) {
        $name = Split-Path -Leaf $file.filename
        $lines = $file.summary.lines
        $percent = if ($lines.count) { 100.0 * $lines.covered / $lines.count } else { 100.0 }
        $kind = if ($coreFiles -contains $name) { 'core' } else { 'adapter' }
        '{0,-14} {1,-8} {2,6:N1}% ({3}/{4} lines)' -f $name, $kind, $percent, $lines.covered, $lines.count
        if ($kind -eq 'core') { $covered += $lines.covered; $total += $lines.count }
    }
    $core = 100.0 * $covered / $total
    'Core line coverage: {0:N2}% ({1}/{2}); gate {3}%' -f $core, $covered, $total, $minimumCore
    if ($core -lt $minimumCore) { throw 'Core coverage is below the gate' }
} finally {
    Pop-Location
}
