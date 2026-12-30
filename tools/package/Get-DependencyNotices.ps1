#requires -Version 7.0
# Generate notices from the exact locked Windows builds of RSExplorer and its search service. Keep identical license
# text once, with the crate, version and original filename for each attribution.
[CmdletBinding()]
param()
Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").ProviderPath
$packages = foreach ($manifest in 'Cargo.toml', 'rsexplorer-index/Cargo.toml') {
    $metadata = cargo metadata --manifest-path "$root/$manifest" --frozen --format-version 1 --filter-platform x86_64-pc-windows-msvc |
        ConvertFrom-Json -AsHashtable -Depth 64
    if ($LASTEXITCODE -ne 0) { throw 'Build the locked Windows release before packaging it.' }
    $metadata.packages
}
# Both have most crates in common.
$packages = $packages | Group-Object { $_.id } | ForEach-Object { $_.Group[0] }
$extra = [IO.File]::ReadAllText("$PSScriptRoot/Extra-Notices.txt").Replace("`r`n", "`n")
$lines = $extra.Split("`n")
$notices = [Collections.Specialized.OrderedDictionary]::new([StringComparer]::Ordinal)
# A library in vendor is a published crate with changes, and keeps its license files.
$vendor = (Join-Path $root 'vendor') + [IO.Path]::DirectorySeparatorChar
$vendored = { !$_.source -and $_.manifest_path.StartsWith($vendor, [StringComparison]::OrdinalIgnoreCase) }
$registry = $packages | Where-Object { $_.source -or (& $vendored) } | Sort-Object name,version -Culture 'en-US'
$local = $packages | Where-Object { !$_.source -and $_.name -notin 'rsexplorer', 'rsexplorer-index' -and !(& $vendored) }
$gpui = (Join-Path $root 'gpui-fast') + [IO.Path]::DirectorySeparatorChar
$summary = [Text.StringBuilder]::new()
[void]$summary.AppendLine("RSExplorer Windows x64 dependency notices").AppendLine()
[void]$summary.AppendLine("The inventory includes build and test dependencies. Identical notices appear once.")
[void]$summary.AppendLine("GPUI Fast and its local crates are covered by GPUI-Fast.txt,")
[void]$summary.AppendLine("and what the search service takes from glint by glint.txt.")
foreach ($pkg in $local) {
    if (!$pkg.manifest_path.StartsWith($gpui, [StringComparison]::OrdinalIgnoreCase) -or $pkg.license -ne 'Apache-2.0') {
        throw "Review the local license of $($pkg.name) before packaging."
    }
}
foreach ($pkg in $registry) {
    $id = "$($pkg.name) $($pkg.version)"
    $folder = Split-Path -Parent $pkg.manifest_path
    # Code taken from elsewhere can keep its license beside it, in a folder of the crate.
    $files = @(Get-ChildItem -LiteralPath $folder -File -Force -Recurse | ForEach-Object {
        $place = [IO.Path]::GetRelativePath($folder, $_.FullName).Replace('\', '/')
        if ($place -notmatch '^(tests|examples|benches|fuzz)/' -and
            ($_.Name -match '^(LICEN[CS]E|COPYING|NOTICE|COPYRIGHT|UNLICENSE|THIRD[_-]PARTY.*)([.-].*)?$' -or $place -eq $pkg.license_file)) {
            [pscustomobject]@{ Place = $place; FullName = $_.FullName }
        }
    } | Sort-Object Place -Culture 'en-US')
    if (!@($files | Where-Object Place -notmatch '/').Count -and $id -cnotin $lines) {
        throw "The crate $id has no local notices. Check its upstream license and add it to Extra-Notices.txt."
    }
    foreach ($file in $files) {
        $text = [IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").TrimEnd()
        if (!$text) { throw "Empty notice for $id in $($file.Place)." }
        if (!$notices.Contains($text)) { $notices.Add($text, [Collections.Generic.List[string]]::new()) }
        $notices[$text].Add("$id  $($file.Place)")
    }
    [void]$summary.AppendLine("$id  $($pkg.license)")
}
$rule = '-' * 72
[void]$summary.AppendLine($rule).AppendLine($extra.TrimEnd())
foreach ($item in $notices.GetEnumerator()) {
    [void]$summary.AppendLine($rule)
    foreach ($reference in $item.Value) { [void]$summary.AppendLine($reference) }
    [void]$summary.AppendLine().AppendLine($item.Key)
}
$summary.ToString().Replace("`r`n", "`n")
