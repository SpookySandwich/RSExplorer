# The part of Test-SearchIndex.ps1 behind the approval prompt. That script starts it, in the PowerShell that comes with
# Windows, so keep to version 5.1 and to plain ASCII here.
#
# It installs the search index service, waits until the measuring has ended, and removes the service, its index and its
# files again. It also removes them when the other script fails or is killed, and in any case after the given time.
#
# Exit codes: 0 all right, 1 not installed, 2 not all removed.
param([Parameter(Mandatory)] [string] $JobFile)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$service = 'RSExplorerIndex'
$folder = 'RSExplorer search index'

# What the service leaves on the PC while it is installed.
function Get-Trace {
    if (Get-Service $service -ErrorAction Ignore) { 'the service' }
    foreach ($place in "HKLM:\SYSTEM\CurrentControlSet\Services\$service", "$env:ProgramFiles\$folder",
        "$env:SystemRoot\System32\config\systemprofile\AppData\Local\$folder") {
        if (Test-Path -LiteralPath $place) { $place }
    }
}

# The drives whose change journal is on. The service turns it on where it is off.
function Get-JournalDrive {
    foreach ($drive in Get-Volume | Where-Object { $_.DriveType -eq 'Fixed' -and $_.FileSystemType -eq 'NTFS' -and $_.DriveLetter }) {
        cmd /c "fsutil usn queryjournal $($drive.DriveLetter): >nul 2>nul"
        if (!$LASTEXITCODE) { $drive.DriveLetter }
    }
}

function Remove-Tree([string] $Path) {
    if (Test-Path -LiteralPath $Path) { Remove-Item -LiteralPath $Path -Recurse -ErrorAction Ignore }
}

# Whoever can write this file is the user who approved.
$job = [IO.File]::ReadAllText($JobFile) | ConvertFrom-Json
$asker = Get-Process -Id $job.Asker
$installed = $false
$before = @()
$failed = 0
$standIn = $null
try {
    if ($job.Rehearse) {
        if ($job.Break -eq 'Install') { throw 'on purpose' }
        $start = New-Object Diagnostics.ProcessStartInfo $job.Measure, "serve `"$($job.Place)`" $($job.Pipe)"
        $start.UseShellExecute = $false
        $start.RedirectStandardInput = $true
        $start.CreateNoWindow = $true
        $installed = $true
        $standIn = [Diagnostics.Process]::Start($start)
        [void][IO.Directory]::CreateDirectory("$($job.Run)\installed")
    } elseif ($job.Remove) {
        $installed = $true
    } else {
        if (@(Get-Trace)) { throw 'The service is there already.' }
        $before = @(Get-JournalDrive)
        $installed = $true
        & $job.Service install --allow-sid $job.User
        if ($LASTEXITCODE) { throw "Installing failed with $LASTEXITCODE." }
    }
    $until = (Get-Date).AddMinutes($job.Minutes)
    $restarted = $false
    while (!$job.Remove -and !(Test-Path -LiteralPath "$($job.Run)\stop") -and !$asker.HasExited -and (Get-Date) -lt $until) {
        if (!$restarted -and !$job.Rehearse -and (Test-Path -LiteralPath "$($job.Run)\restart")) {
            $restarted = $true
            Restart-Service $service
        }
        Start-Sleep -Milliseconds 100
    }
} catch {
    $failed = 1
    # For the other script to show. It names no file of the user's.
    try { [IO.File]::WriteAllText("$($job.Run)\error", $_.Exception.Message) } catch { }
} finally {
    if ($job.Rehearse) {
        if ($standIn) {
            $standIn.StandardInput.Close()
            if (!$standIn.WaitForExit(20000)) { $standIn.Kill() }
        }
        if ($job.Break -ne 'Remove') { Remove-Tree "$($job.Run)\installed" }
        if (Test-Path -LiteralPath "$($job.Run)\installed") { $failed = 2 }
    } elseif ($installed) {
        # Never when the service was there before: that one is not this test's to remove.
        $ErrorActionPreference = 'Continue'
        & $job.Service uninstall
        if ($LASTEXITCODE -or @(Get-Trace)) { $failed = 2 }
        if (!$job.Remove) {
            foreach ($drive in Get-JournalDrive | Where-Object { $_ -notin $before }) { cmd /c "fsutil usn deletejournal /d ${drive}: >nul 2>nul" }
        }
    }
}
exit $failed
