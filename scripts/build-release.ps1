# Builds the speed-optimized release executable with local paths remapped out
# of the binary. Used by packaging, CI and local deployment.
param([switch]$Offline)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
# Environment rustflags replace .cargo/config.toml rustflags, so repeat the
# static CRT and CPU baseline here.
$flags = @('-C', 'target-feature=+crt-static', '-C', 'target-cpu=x86-64-v2')
if ($previousFlags) {
    $flags += $previousFlags.Split([char]31)
} elseif ($env:RUSTFLAGS) {
    $flags += $env:RUSTFLAGS -split '\s+' | Where-Object { $_ }
}
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $env:USERPROFILE '.rustup' }
# More specific mappings come last so they win. Both path spellings can occur.
foreach ($mapping in @(
    @($env:USERPROFILE, '/user'),
    @($cargoHome, '/cargo'),
    @($rustupHome, '/rustup'),
    @($root, '/build')
)) {
    if ($mapping[0]) {
        $path = [IO.Path]::GetFullPath($mapping[0]).TrimEnd('\', '/')
        $flags += "--remap-path-prefix=$path=$($mapping[1])"
        $flags += "--remap-path-prefix=$($path.Replace('\', '/'))=$($mapping[1])"
    }
}
Push-Location -LiteralPath $root
try {
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]31
    $arguments = @('build', '--release', '--locked')
    if ($Offline) { $arguments += '--offline' }
    & cargo @arguments
    if ($LASTEXITCODE -ne 0) { throw 'Release build failed' }
} finally {
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
    Pop-Location
}
