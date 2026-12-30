#requires -Version 7.0
<#
.SYNOPSIS
Throws if a file contains a user's profile folder or the name of the current user's folder.
#>
[CmdletBinding()]
param([Parameter(Mandatory)] [string] $Path)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$bytes = [IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $Path).Path)
$user = [regex]::Escape((Split-Path -Leaf $HOME))
$pattern = "(?i)[a-z]:[\\/]+Users[\\/]+(?!Public\b)[\w.-]+|[\\/]$user[\\/]"
foreach ($encoding in [Text.Encoding]::Latin1, [Text.Encoding]::Unicode) {
    # A UTF-16 string can start on an odd byte.
    foreach ($start in 0, 1) {
        $found = [regex]::Matches($encoding.GetString($bytes, $start, $bytes.Length - $start), $pattern)
        if ($found.Count) {
            throw "$Path names a user folder $($found.Count) times. Build it with tools/package/Build-Release.ps1."
        }
        if ($encoding -eq [Text.Encoding]::Latin1) { break }
    }
}
