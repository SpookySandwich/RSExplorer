#requires -Version 7.0
<#
.SYNOPSIS
Packages an existing Windows x64 release of RSExplorer and its search service as the portable ZIP.
#>
[CmdletBinding()]
param(
    # The folder with rsexplorer.exe and rsexplorer-index.exe.
    [string] $Build = (Join-Path $PSScriptRoot '../../target/publish/release')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if (!$IsWindows) { throw 'Run the packager in PowerShell 7 on Windows.' }

$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$output = Join-Path $root 'target/package'

function Get-CrateVersion([string] $Manifest) {
    [regex]::Match((Get-Content -LiteralPath "$root/$Manifest" -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
}

function Assert-RSExplorerX64([string] $Path, [string] $Version) {
    $stream = [IO.File]::OpenRead($Path)
    try {
        $reader = [System.Reflection.PortableExecutable.PEReader]::new($stream)
        try {
            $headers = $reader.PEHeaders
            if (!$headers.IsExe -or $headers.IsDll -or $headers.CoffHeader.Machine -ne 'Amd64' -or
                $headers.PEHeader.Magic -ne 'PE32Plus') { throw 'Expected a Windows x64 RSExplorer executable.' }
        } finally { $reader.Dispose() }
    } finally { $stream.Dispose() }
    # build.rs builds without an icon and a version where the Windows SDK has no rc.exe. Do not publish that.
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path)
    $expected = ($Version -replace '[-+].*') + '.0'
    if ($info.ProductName -cne 'RSExplorer' -or $info.ProductVersion -ne $expected) {
        throw "Expected RSExplorer $expected, found '$($info.ProductName) $($info.ProductVersion)'. Build it again with the Windows SDK installed."
    }
}

function Assert-OnlyWindowsLibraries([string] $Path) {
    $reader = [System.Reflection.PortableExecutable.PEReader]::new([IO.File]::OpenRead($Path))
    try {
        # One descriptor of five DWORDs for each library, the fourth its name, up to an empty one.
        $table = $reader.GetSectionData($reader.PEHeaders.PEHeader.ImportTableDirectory.RelativeVirtualAddress).GetReader()
        while ($true) {
            $descriptor = foreach ($field in 1..5) { $table.ReadInt32() }
            if (!$descriptor[3]) { break }
            $text = $reader.GetSectionData($descriptor[3]).GetReader()
            $name = -join $(while ($byte = $text.ReadByte()) { [char] $byte })
            if ($name -match '^(vcruntime|msvcp|concrt)\d') {
                throw "$Path needs $name, which does not come with Windows. Build it with tools/package/Build-Release.ps1."
            }
        }
    } finally { $reader.Dispose() }
}

$release = Get-CrateVersion 'Cargo.toml'
$archive = Join-Path $output 'RSExplorer-portable.zip'
$work = Join-Path $output ([guid]::NewGuid().ToString('N'))
$stage = Join-Path $work 'payload'
try {
    [void][IO.Directory]::CreateDirectory("$stage/licenses")
    Copy-Item -LiteralPath "$Build/rsexplorer.exe" -Destination "$stage/RSExplorer.exe"
    Copy-Item -LiteralPath "$Build/rsexplorer-index.exe" -Destination "$stage/rsexplorer-index.exe"
    Assert-RSExplorerX64 "$stage/RSExplorer.exe" $release
    # The service has a version of its own. A higher one makes RSExplorer ask to install it anew.
    Assert-RSExplorerX64 "$stage/rsexplorer-index.exe" (Get-CrateVersion 'rsexplorer-index/Cargo.toml')
    foreach ($program in "$stage/RSExplorer.exe", "$stage/rsexplorer-index.exe") {
        Assert-OnlyWindowsLibraries $program
        & "$PSScriptRoot/Assert-NoPersonalPaths.ps1" $program
        # Such a build takes made-up data, and an index behind any pipe, from its environment.
        if ([Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($program)).Contains('RSEXPLORER_COMPARE_')) {
            throw "$program is a comparison build. Build it with tools/package/Build-Release.ps1."
        }
    }
    Copy-Item -LiteralPath "$root/LICENSE" -Destination "$stage/LICENSE.txt"
    $notices = & "$PSScriptRoot/Get-DependencyNotices.ps1"
    Set-Content -LiteralPath "$stage/licenses/Dependencies.txt" -Value $notices -NoNewline -Encoding utf8NoBOM
    # LICENSE-APACHE in a Windows checkout can be a text file containing only a symlink target.
    Copy-Item -LiteralPath "$root/gpui-fast/LICENSE" -Destination "$stage/licenses/GPUI-Fast.txt"
    # The stand-ins for icons that Windows lacks.
    Copy-Item -LiteralPath "$root/assets/icons/LICENSE" -Destination "$stage/licenses/Fluent-UI-System-Icons.txt"
    # The search service is made from glint.
    Copy-Item -LiteralPath "$root/rsexplorer-index/LICENSE-glint.txt" -Destination "$stage/licenses/glint.txt"
    # The standard library is part of every Rust program. rustc carries the notices of its own version.
    Copy-Item -LiteralPath (Join-Path (rustc --print sysroot) 'share/doc/rust/COPYRIGHT-library.html') -Destination "$stage/licenses/Rust-standard-library.html"
    $guide = (Get-Content -LiteralPath "$PSScriptRoot/Portable.txt" -Raw).Replace('{release}', $release)
    Set-Content -LiteralPath "$stage/README.txt" -Value $guide -NoNewline -Encoding utf8NoBOM

    $hashes = foreach ($file in Get-ChildItem -LiteralPath $stage -File -Recurse | Sort-Object FullName) {
        $relative = [IO.Path]::GetRelativePath($stage, $file.FullName).Replace('\', '/')
        $hash = (Get-FileHash -LiteralPath $file.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash *$relative"
    }
    Set-Content -LiteralPath "$stage/SHA256SUMS.txt" -Value $hashes -Encoding ascii
    # Publish only after successful validation and ZIP creation. Never reuse a staging tree.
    $temporary = Join-Path $work 'package.zip'
    [IO.Compression.ZipFile]::CreateFromDirectory($stage, $temporary)
    [IO.File]::Move($temporary, $archive, $true)
    Get-FileHash -LiteralPath $archive -Algorithm SHA256
} finally {
    if ([IO.Directory]::Exists($work)) {
        $resolved = (Resolve-Path -LiteralPath $work).ProviderPath
        if ($resolved -cne $work -or (Split-Path -Parent $resolved) -cne $output -or
            (Split-Path -Leaf $resolved) -notmatch '^[0-9a-f]{32}$' -or (Get-Item -LiteralPath $resolved).LinkType) {
            throw "Unexpected staging directory $resolved."
        }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
