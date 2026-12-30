#requires -Version 7.0
<#
.SYNOPSIS
Installs the search index service for a few minutes, measures it, compares its answers with the folders themselves,
and removes everything again.

.DESCRIPTION
Windows asks for approval once, for Windows PowerShell. The approved part, Test-SearchIndex.Approved.ps1, installs the service, waits until the measuring has ended, and then
removes the service, its index and its files. It also does so when the measuring fails, when this window is closed or
its process is killed, and in any case after -Minutes.

It prints counts and times, never the name of a file or folder, and sends nothing anywhere.

Build both programs first, in the folder rsexplorer-index:
  cargo build --release --features rehearsal --bins --examples

-Rehearse tries all of this without an administrator's rights and without the service: a stand-in answers for a
made-up folder instead. -Remove only removes what an interrupted run may have left, such as after a power cut.
#>
[CmdletBinding(DefaultParameterSetName = 'Measure')]
param(
    [Parameter(ParameterSetName = 'Rehearse', Mandatory)] [switch] $Rehearse,
    # Makes one step of a rehearsal fail, to see that everything is removed all the same.
    [Parameter(ParameterSetName = 'Rehearse')] [ValidateSet('', 'Install', 'Measure', 'Remove')] [string] $Break = '',
    [Parameter(ParameterSetName = 'Remove', Mandatory)] [switch] $Remove,
    # The folder with rsexplorer-index.exe and examples\measure.exe.
    [string] $Build = (Join-Path $PSScriptRoot '../target/release'),
    [ValidateRange(1, 120)] [int] $Minutes = 60
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$service = 'RSExplorerIndex'
$folder = 'RSExplorer search index'

# What can be seen of the service without an administrator's rights.
function Get-Traces {
    if (Get-Service $service -ErrorAction Ignore) { 'the service' }
    if (Test-Path -LiteralPath "$env:ProgramFiles\$folder") { 'its program folder' }
}
# Says something without the user's own folder in it, in case the output is passed on.
function Say([string] $Text) { Write-Host $Text.Replace($env:USERPROFILE, '~') }

function New-MadeUpFolder([string] $Path) {
    $words = 'report', 'Photo', 'Café menü', '報告', 'レポート', 'notes', 'data_v2', 'Ärger', 'x86', 'emoji 🙂'
    foreach ($i in 1..40) {
        $below = [IO.Directory]::CreateDirectory("$Path\$($words[$i % 10]) $($i % 7)\$($words[$i % 3]) $i")
        foreach ($j in 1..40) {
            $name = '{0} {1}.{2}' -f $words[($i * $j) % 10], ($i * $j), ('txt', 'dll', 'jpg', 'docx')[$j % 4]
            [IO.File]::WriteAllText("$($below.FullName)\$name", 'x' * $j)
        }
    }
    # A link is listed and never followed.
    [void](New-Item -ItemType Junction -Path "$Path\link" -Target $env:SystemRoot)
}

$programs = (Resolve-Path -LiteralPath $Build).ProviderPath
$programs = @{ Service = "$programs\rsexplorer-index.exe"; Measure = "$programs\examples\measure.exe" }
foreach ($program in $programs.Values) { if (!(Test-Path -LiteralPath $program)) { throw "Build first: $program is missing." } }
$me = [Security.Principal.WindowsIdentity]::GetCurrent()
if (!$Rehearse -and ([Security.Principal.WindowsPrincipal] $me).IsInRole('Administrators')) {
    throw 'Run this as yourself, not as an administrator: the program asks the service as you do.'
}
if (!$Rehearse -and !$Remove -and @(Get-Traces)) { throw 'The service is there already. This test installs and removes its own.' }

$run = Join-Path ([IO.Path]::GetTempPath()) "rsexplorer-index-test-$([guid]::NewGuid().ToString('N'))"
$scratch = "$run\scratch"
$pipe = "rsexplorer-index-test-$PID"
$helper = $null
$right = $false
try {
    [void][IO.Directory]::CreateDirectory($scratch)
    if ($Rehearse) { New-MadeUpFolder $scratch }
    $job = @{
        Asker = $PID; Run = $run; Service = $programs.Service; Measure = $programs.Measure; User = $me.User.Value
        Minutes = $Minutes; Rehearse = [bool] $Rehearse; Break = $Break; Remove = [bool] $Remove; Place = $scratch; Pipe = $pipe
    }
    ConvertTo-Json $job | Set-Content -LiteralPath "$run\job.json" -Encoding utf8NoBOM
    $approved = [IO.Path]::ChangeExtension($PSCommandPath, 'Approved.ps1')
    $arguments = '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', "`"$approved`"", "`"$run\job.json`""
    # The one that comes with Windows. PowerShell from the Store can't be started as an administrator everywhere.
    $shell = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
    $how = @{ FilePath = $shell; ArgumentList = $arguments; WindowStyle = 'Hidden'; PassThru = $true }
    if (!$Rehearse) { $how.Verb = 'RunAs' }
    $clock = [Diagnostics.Stopwatch]::StartNew()
    $helper = Start-Process @how
    if ($Remove) { $helper.WaitForExit(); throw 'Only removing was asked for.' }

    $running = if ($Rehearse) { { Test-Path -LiteralPath "$run\installed" } } else { { [bool](Get-Service $service -ErrorAction Ignore | Where-Object Status -eq 'Running') } }
    while (!(& $running)) {
        if ($helper.HasExited) {
            throw "The service was not installed. $(if (Test-Path -LiteralPath "$run\error") { [IO.File]::ReadAllText("$run\error") })"
        }
        if ($clock.Elapsed.TotalMinutes -gt 3) { throw 'The service does not start.' }
        Start-Sleep -Milliseconds 20
    }
    Say "Installed and running after $([math]::Round($clock.Elapsed.TotalSeconds, 1)) s"
    if ($Rehearse) { $clock.Restart() }
    if ($Break -eq 'Measure') { throw 'The measuring failed on purpose.' }

    $arguments = if ($Rehearse) { 'report', $scratch, '--pipe', $pipe, $scratch } else { 'report', $scratch }
    & $programs.Measure @arguments
    $right = !$LASTEXITCODE

    if (!$Rehearse) {
        $process = (Get-CimInstance Win32_Service -Filter "Name='$service'").ProcessId
        $memory = Get-Process -Id $process
        Say ('Memory of the service: {0:n0} MB of its own, {1:n0} MB in use, {2:n0} MB at most' -f
            ($memory.PrivateMemorySize64 / 1MB), ($memory.WorkingSet64 / 1MB), ($memory.PeakWorkingSet64 / 1MB))
        # The second start takes the snapshot of the first.
        $clock.Restart()
        [IO.File]::WriteAllText("$run\restart", '')
        while ((Get-CimInstance Win32_Service -Filter "Name='$service'").ProcessId -in 0, $process) {
            if ($clock.Elapsed.TotalMinutes -gt 3) { throw 'The service does not start again.' }
            Start-Sleep -Milliseconds 20
        }
        Say "Stopped, saved its index and started again after $([math]::Round($clock.Elapsed.TotalSeconds, 1)) s. Once more:"
        & $programs.Measure report $scratch
        $right = $right -and !$LASTEXITCODE
    }
} catch {
    if (!$Remove -or !$helper) { Say "Ended early. $($_.Exception.Message)" }
} finally {
    $left = @()
    if ($helper) {
        [IO.File]::WriteAllText("$run\stop", '')
        # Saving the index and stopping can take a while on large drives.
        if (!$helper.WaitForExit(300000)) { $left += 'the approved part, which still runs' }
        elseif ($helper.ExitCode -eq 2) { $left += 'something that could not be removed' }
    }
    if ($Rehearse) {
        if (Test-Path -LiteralPath "$run\installed") { $left += 'the stand-in' }
    } else {
        $left += @(Get-Traces)
    }
    # The link goes by itself, so that nothing behind it is touched.
    if (Test-Path -LiteralPath "$scratch\link") { [IO.Directory]::Delete("$scratch\link") }
    Remove-Item -LiteralPath $run -Recurse -Force -ErrorAction Ignore
    if (Test-Path -LiteralPath $run) { $left += 'the folder of this test' }
    if ($Remove) {
        # Of runs whose process was killed.
        foreach ($old in Get-ChildItem ([IO.Path]::GetTempPath()) -Directory -Filter 'rsexplorer-index-test-*') {
            if (Test-Path -LiteralPath "$old\scratch\link") { [IO.Directory]::Delete("$old\scratch\link") }
            Remove-Item -LiteralPath $old -Recurse -Force -ErrorAction Ignore
        }
    }
    if ($left) {
        Say "NOT EVERYTHING IS REMOVED: $($left -join ', '). Run this script with -Remove."
    } else {
        Say 'Everything is removed again.'
    }
}
exit $(if ($left) { 3 } elseif ($right -or $Remove -and $helper) { 0 } else { 1 })
