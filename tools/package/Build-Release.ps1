#requires -Version 7.0
<#
.SYNOPSIS
Builds RSExplorer and its search service to publish: without this computer's folder names in them, and able
to start on a PC without the Visual C++ runtime.
.DESCRIPTION
Rust writes the source path of every crate into an executable, for panic messages. Those paths
start in the builder's user folder. This gives them neutral names, in a target folder of its own
so an ordinary build is not rebuilt each time. It also links the C runtime into the executable:
VCRUNTIME140.dll comes with other programs, not with Windows.

It keeps to your own cargo settings, such as CARGO_BUILD_JOBS or a compiler cache. To run cargo through a
script of yours, one that lets a single build run at a time for example, pass it as -Cargo.
#>
[CmdletBinding()]
param([string] $Cargo = 'cargo')

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$crates = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
$rustup = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $HOME '.rustup' }

# rustc uses the last prefix that matches, so the most specific come last.
$names = [ordered]@{ $HOME = 'home'; $rustup = 'rustup'; $crates = 'cargo'; $root = 'rsexplorer' }
Get-ChildItem -Directory -Path (Join-Path $crates 'registry/src') -ErrorAction SilentlyContinue |
    ForEach-Object { $names[$_.FullName] = 'crates' }
$flags = @('-Ctarget-feature=+crt-static')
$flags += foreach ($name in $names.GetEnumerator()) { "--remap-path-prefix=$($name.Key)=$($name.Value)" }

$before = $env:CARGO_ENCODED_RUSTFLAGS
try {
    # This form separates flags with U+001F, so a folder name may contain spaces.
    $env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1f
    # The service is a program of its own, with its own lock file, and never loads the interface.
    foreach ($manifest in 'Cargo.toml', 'rsexplorer-index/Cargo.toml') {
        & $Cargo build --release --locked --manifest-path "$root/$manifest" --target-dir "$root/target/publish"
        if ($LASTEXITCODE) { throw "Building $manifest failed with exit code $LASTEXITCODE." }
    }
} finally { $env:CARGO_ENCODED_RUSTFLAGS = $before }

foreach ($program in 'rsexplorer.exe', 'rsexplorer-index.exe') {
    & "$PSScriptRoot/Assert-NoPersonalPaths.ps1" "$root/target/publish/release/$program"
    Get-Item "$root/target/publish/release/$program"
}
