# Builds the release executable and the portable ZIP in dist/. Never launches
# the app and uploads nothing.
param([switch]$Offline)
$ErrorActionPreference = 'Stop'
# Windows PowerShell 5.1 writes backslash ZIP entry names that other systems misread.
if ($PSVersionTable.PSEdition -ne 'Core') { throw 'Run packaging with pwsh (PowerShell 7 or later).' }
$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
try {
    & (Join-Path $PSScriptRoot 'build-release.ps1') -Offline:$Offline
    $metadata = (& cargo metadata --locked --format-version 1) | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read locked dependency metadata' }
    $version = ($metadata.packages | Where-Object { $_.name -eq 'codexresumer' }).version

    # License texts of every crate linked into the executable, from Cargo.lock.
    # Build-only dependencies (resource compiler) are not shipped.
    $tree = & cargo tree --locked --edges normal --prefix none --format '{p}' --target x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw 'Cannot list linked dependencies' }
    $linked = @{}
    foreach ($line in $tree) {
        $parts = $line.Trim() -split ' '
        if ($parts.Count -ge 2) { $linked["$($parts[0]) $($parts[1].TrimStart('v'))"] = $true }
    }
    $notices = [Collections.Generic.List[string]]::new()
    $notices.Add('Third-party software linked into codexresumer.exe')
    foreach ($package in $metadata.packages | Where-Object { $_.source } | Sort-Object name, version) {
        if (-not $linked.ContainsKey("$($package.name) $($package.version)")) { continue }
        $notices.Add("==== $($package.name) $($package.version) - $($package.license) ====")
        $folder = Split-Path -Parent $package.manifest_path
        $files = Get-ChildItem -LiteralPath $folder -File | Where-Object { $_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|UNLICENSE)' }
        if (-not $files) { throw "Missing license text for $($package.name) $($package.version)" }
        foreach ($file in $files) {
            $notices.Add("--- $($file.Name) ---")
            $notices.Add([IO.File]::ReadAllText($file.FullName).TrimEnd())
        }
    }
    $stageRoot = Join-Path $root ('target\package\' + [Guid]::NewGuid())
    $stage = Join-Path $stageRoot "CodexResumer-$version"
    New-Item -ItemType Directory -Path $stage | Out-Null
    Copy-Item -LiteralPath (Join-Path $root 'target\release\codexresumer.exe') -Destination $stage
    Copy-Item -LiteralPath (Join-Path $root 'LICENSE'), (Join-Path $root 'README.md') -Destination $stage
    [IO.File]::WriteAllText((Join-Path $stage 'THIRD_PARTY_LICENSES.txt'), ($notices -join "`r`n`r`n") + "`r`n", [Text.UTF8Encoding]::new($false))

    $dist = Join-Path $root 'dist'
    New-Item -ItemType Directory -Force -Path $dist | Out-Null
    $zip = Join-Path $dist "CodexResumer-$version-windows-x64-portable.zip"
    if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip }
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, $zip, [IO.Compression.CompressionLevel]::Optimal, $true)
    $hash = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    "Created $([IO.Path]::GetFileName($zip)) (SHA-256 $hash). Nothing was uploaded or launched."
} finally {
    Pop-Location
}
