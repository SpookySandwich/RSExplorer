#requires -Version 7.0
<#
.SYNOPSIS
Makes RSExplorer-setup.exe from the files of RSExplorer-portable.zip.
.DESCRIPTION
Compiles Setup.iss with the pinned Inno Setup. It does so twice: once without compression, to look into what goes out,
and then for good. Nothing is installed or run here except Inno Setup's compiler.
#>
[CmdletBinding()]
param(
    # A folder with the files, in place of those in the ZIP. The test of an update makes an older setup this way.
    [string] $Files,
    [string] $Version,
    [string] $Output
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$package = Join-Path $root 'target/package'
if (!$Output) { $Output = $package }
if (!$Version) {
    $Version = [regex]::Match((Get-Content -LiteralPath "$root/Cargo.toml" -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
}
$compiler = & "$PSScriptRoot/Get-InnoSetup.ps1"
$work = Join-Path $package ([guid]::NewGuid().ToString('N'))

function Invoke-Compiler([string] $Folder, [string[]] $Options) {
    & $compiler --quiet "--define=Files=$Files" "--define=Version=$Version" "--output-dir=$Folder" @Options "$PSScriptRoot/Setup.iss"
    if ($LASTEXITCODE) { throw "Compiling Setup.iss failed with exit code $LASTEXITCODE." }
    Join-Path $Folder 'RSExplorer-setup.exe'
}

try {
    [void][IO.Directory]::CreateDirectory($work)
    if (!$Files) {
        $Files = Join-Path $work 'files'
        [IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $package 'RSExplorer-portable.zip'), $Files)
    }
    $Files = (Resolve-Path -LiteralPath $Files).ProviderPath
    # Setup compares this version with the installed one, so the two have to agree.
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo("$Files/RSExplorer.exe")
    $program = "$($info.FileMajorPart).$($info.FileMinorPart).$($info.FileBuildPart)"
    if ($program -ne $Version) { throw "RSExplorer.exe has version $program, not $Version." }

    # Without compression every file, message and path in the setup can be read as it is.
    $open = Invoke-Compiler (Join-Path $work 'open') '--no-compression'
    & "$PSScriptRoot/Assert-NoPersonalPaths.ps1" $open
    $contents = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($open))
    foreach ($file in Get-ChildItem -LiteralPath $Files -File -Recurse) {
        $inside = $contents.Contains([Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes($file.FullName)), [StringComparison]::Ordinal)
        # These two describe the ZIP.
        if ($inside -ne ($file.Name -notin 'README.txt', 'SHA256SUMS.txt')) {
            throw "$($file.Name) is $($inside ? 'in the setup, but belongs to the ZIP alone' : 'missing from the setup')."
        }
    }

    $setup = Invoke-Compiler (Join-Path $work 'packed') @()
    & "$PSScriptRoot/Assert-NoPersonalPaths.ps1" $setup
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo($setup)
    if ($info.ProductName.Trim() -cne 'RSExplorer' -or $info.ProductVersion.Trim() -ne $Version) {
        throw "Expected the setup of RSExplorer $Version, found '$($info.ProductName) $($info.ProductVersion)'."
    }
    [void][IO.Directory]::CreateDirectory($Output)
    $target = Join-Path $Output 'RSExplorer-setup.exe'
    [IO.File]::Move($setup, $target, $true)
    Get-FileHash -LiteralPath $target -Algorithm SHA256
} finally {
    if ([IO.Directory]::Exists($work)) {
        $resolved = (Resolve-Path -LiteralPath $work).ProviderPath
        if ($resolved -cne $work -or (Split-Path -Parent $resolved) -cne $package -or
            (Split-Path -Leaf $resolved) -notmatch '^[0-9a-f]{32}$' -or (Get-Item -LiteralPath $resolved).LinkType) {
            throw "Unexpected working directory $resolved."
        }
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
