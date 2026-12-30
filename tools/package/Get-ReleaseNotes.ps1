#requires -Version 7.0
<#
.SYNOPSIS
Prints what CHANGELOG.md says about this version, as the notes of its release, and checks that the READMEs name it.
#>
[CmdletBinding()]
param(
    # The tag of the release, if there is one. It has to name the version in Cargo.toml.
    [string] $Tag
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$version = [regex]::Match((Get-Content -LiteralPath "$root/Cargo.toml" -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
if ($Tag -and $Tag -cne "v$version") { throw "The tag is $Tag, but Cargo.toml has version $version." }
foreach ($readme in 'README.md', 'README.zh-CN.md') {
    if (!(Get-Content -LiteralPath "$root/$readme" -Raw).Contains("/badge/version-$version-")) { throw "The badge in $readme names another version than $version." }
}

$changes = (Get-Content -LiteralPath "$root/CHANGELOG.md" -Raw).Replace("`r`n", "`n")
$section = [regex]::Match($changes, "(?ms)^## $([regex]::Escape($version))(?: [^\n]*)?\n(.*?)(?=^## |\z)")
$notes = $section.Groups[1].Value.Trim()
if (!$notes) { throw "CHANGELOG.md has nothing about version $version." }
# A release page has no folder that a relative link could start from.
if ($notes -match '\]\((?!https://)') { throw "CHANGELOG.md: write the links of version $version out in full." }
$notes
