#requires -Version 7.0
<#
.SYNOPSIS
Unpacks the pinned version of Inno Setup into target/inno-setup and prints the path of its compiler.
.DESCRIPTION
It comes from the project's own releases and runs only if it has the hash below. Portable mode makes it a folder and
nothing more: no entry among the installed apps, no shortcuts and no administrator's rights.

To raise the version, take the new hash from https://github.com/jrsoftware/issrc/releases and compare it with
`gh release verify-asset <tag> <file> --repo jrsoftware/issrc`.
#>
[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$version = '7.1.1'
$hash = '8a5a6711c3766a6e5fb74f280ba0e3551e719ce94538d901fdbd1f8f9920b3f0'

$target = Join-Path (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path 'target/inno-setup'
$folder = Join-Path $target $version
$compiler = Join-Path $folder 'ISCC.exe'
if (!(Test-Path -LiteralPath $compiler)) {
    [void][IO.Directory]::CreateDirectory($target)
    $download = Join-Path $target "innosetup-$version-x64.exe"
    if (!(Test-Path -LiteralPath $download)) {
        $address = "https://github.com/jrsoftware/issrc/releases/download/is-$($version.Replace('.', '_'))/innosetup-$version-x64.exe"
        Invoke-WebRequest -Uri $address -OutFile $download -MaximumRetryCount 3 -RetryIntervalSec 5
    }
    $found = (Get-FileHash -LiteralPath $download -Algorithm SHA256).Hash
    if ($found -ne $hash) {
        Remove-Item -LiteralPath $download
        throw "Inno Setup $version should have the SHA-256 $hash, not $found."
    }
    $unpack = Start-Process -FilePath $download -Wait -PassThru -ArgumentList @(
        '/PORTABLE=1', '/CURRENTUSER', '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', '/LANG=english', "/DIR=`"$folder`"")
    if ($unpack.ExitCode -or !(Test-Path -LiteralPath $compiler)) {
        throw "Unpacking Inno Setup failed with exit code $($unpack.ExitCode)."
    }
}
$compiler
