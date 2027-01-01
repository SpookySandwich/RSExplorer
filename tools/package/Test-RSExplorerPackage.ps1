#requires -Version 7.0
<#
.SYNOPSIS
Checks a previously built ZIP against the release and notices without launching either executable.
#>
[CmdletBinding()]
param(
    # The folder the package was made from.
    [string] $Build = (Join-Path $PSScriptRoot '../../target/publish/release')
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$output = Join-Path $root 'target/package'
$archive = Join-Path $output 'RSExplorer-portable.zip'
$work = Join-Path $output ([guid]::NewGuid().ToString('N'))
$sources = @{
    'RSExplorer.exe' = "$Build/rsexplorer.exe"
    'rsexplorer-index.exe' = "$Build/rsexplorer-index.exe"
    'LICENSE.txt' = "$root/LICENSE"
    'licenses/GPUI-Fast.txt' = "$root/gpui-fast/LICENSE"
    'licenses/Fluent-UI-System-Icons.txt' = "$root/assets/icons/LICENSE"
    'licenses/glint.txt' = "$root/rsexplorer-index/LICENSE-glint.txt"
    'licenses/Rust-standard-library.html' = Join-Path (rustc --print sysroot) 'share/doc/rust/COPYRIGHT-library.html'
}
$expected = @($sources.Keys) + 'README.txt' + 'licenses/Dependencies.txt'

$zip = [IO.Compression.ZipFile]::OpenRead($archive)
try {
    $entries = @($zip.Entries | ForEach-Object FullName)
    if (Compare-Object ($expected + 'SHA256SUMS.txt') $entries -CaseSensitive) {
        throw "Unexpected ZIP contents in $archive. Found $entries."
    }
    [IO.Compression.ZipFileExtensions]::ExtractToDirectory($zip, $work)
    $checksums = Get-Content -LiteralPath "$work/SHA256SUMS.txt" -Encoding ascii
    $actual = foreach ($path in $expected) {
        $hash = (Get-FileHash -LiteralPath "$work/$path" -Algorithm SHA256).Hash
        if ($sources.ContainsKey($path) -and $hash -ne (Get-FileHash -LiteralPath $sources[$path]).Hash) {
            throw "Source mismatch for $path."
        }
        "$($hash.ToLowerInvariant()) *$path"
    }
    if (Compare-Object $actual $checksums -CaseSensitive) { throw 'SHA256SUMS.txt mismatch.' }
    $notices = & "$PSScriptRoot/Get-DependencyNotices.ps1"
    if ((Get-Content -LiteralPath "$work/licenses/Dependencies.txt" -Raw) -cne $notices) {
        throw 'Dependency notices differ from the locked Windows build.'
    }
    $gpui = Get-Content -LiteralPath "$work/licenses/GPUI-Fast.txt" -Raw
    if ($gpui -notmatch 'Zed Industries' -or $gpui -notmatch 'Longbridge' -or $gpui -notmatch 'END OF TERMS AND CONDITIONS') {
        throw 'GPUI license is incomplete.'
    }
    if ((Get-Content -LiteralPath "$work/licenses/glint.txt" -Raw) -notmatch 'Copyright \(c\) 2025-2026 Shadi Sadi') {
        throw 'The license of glint is incomplete.'
    }
    foreach ($term in 'microsoft/terminal', 'EricLengyel/Slug') {
        if (!$notices.Contains($term)) { throw "Missing the notice of $term, which GPUI's Windows renderer adapts." }
    }
    $guide = Get-Content -LiteralPath "$work/README.txt" -Raw
    $release = [regex]::Match((Get-Content -LiteralPath "$root/Cargo.toml" -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
    if (!$guide.StartsWith("RSExplorer $release ") -or $guide -match '\{\w+\}') { throw 'README.txt does not name this release.' }
    foreach ($term in 'rsexplorer-index.exe', '--uninstall', 'licenses/glint.txt') {
        if (!$guide.Contains($term)) { throw "README.txt does not mention $term." }
    }
    Write-Output "Verified $($entries.Count) entries in $archive"
} finally {
    $zip.Dispose()
    if ([IO.Directory]::Exists($work)) {
        $resolved = (Resolve-Path -LiteralPath $work).ProviderPath
        if ($resolved -cne $work -or (Split-Path -Parent $resolved) -cne $output -or
            (Split-Path -Leaf $resolved) -notmatch '^[0-9a-f]{32}$' -or (Get-Item -LiteralPath $resolved).LinkType) {
            throw "Unexpected staging directory $resolved."
        }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
