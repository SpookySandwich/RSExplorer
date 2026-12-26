param([string]$Folder = '', [switch]$Relaunch)
# Puts this instance's RSExplorer and an Explorer window on the same folder, at the same place
# and size, without activating either. With -Relaunch, installs this worktree's release build
# (and only touches the RSExplorer running from this instance's install path).
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not $Folder) { $Folder = $script:DefaultFolder }

if ($Relaunch) {
  Get-RSExplorerProcess | Stop-Process -Force
  Start-Sleep -Milliseconds 500
  New-Item -ItemType Directory -Force (Split-Path $script:Exe) | Out-Null
  Copy-Item (Join-Path $script:Repo 'target\release\rsexplorer.exe') $script:Exe -Force
  # PrintWindow cannot see the Mica backdrop DWM composes behind the window, so the test copy
  # runs with a plain opaque surface and captures show every pixel of the interface.
  $env:RSEXPLORER_OPAQUE = '1'
  $p = Start-Process -FilePath $script:Exe -ArgumentList '--no-activate', "`"$Folder`"" -PassThru
  for ($i = 0; $i -lt 75; $i++) { Start-Sleep -Milliseconds 200; $p.Refresh(); if ($p.MainWindowHandle -ne 0) { break } }
  Start-Sleep -Milliseconds 900
}

$ex = Get-ExplorerWindow $Folder
if ($ex -eq [IntPtr]::Zero -and $env:WF_EXPLORER_HWND) { $ex = [IntPtr][int64]$env:WF_EXPLORER_HWND }
if ($ex -eq [IntPtr]::Zero) {
  # Opening an Explorer window always takes the user's focus, so it is never done silently.
  # Navigate your existing Explorer window back to the folder (UI Automation on its address
  # bar), or set $env:WF_EXPLORER_HWND to its handle.
  "explorer: no window titled '$((Split-Path $Folder -Leaf)) - File Explorer'. Not opening one: that would steal the user's focus."
}
$wf = Get-RSExplorerWindow
if ($ex -ne [IntPtr]::Zero) { Set-WindowPlace $ex }
if ($wf -ne [IntPtr]::Zero) { Set-WindowPlace $wf }
Start-Sleep -Milliseconds 700
"instance '$($script:Instance)' exe $($script:Exe) folder $Folder"
foreach ($pair in @(@('explorer', $ex), @('rsexplorer', $wf))) {
  if ($pair[1] -eq [IntPtr]::Zero) { "$($pair[0]): not found"; continue }
  $r = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect($pair[1], [ref]$r) | Out-Null
  $o = Get-ClientOrigin $pair[1]
  '{0}: hwnd {1} pid {2} window {3}x{4} at {5},{6} client {7}x{8} (client origin on screen {9},{10})' -f $pair[0], $pair[1], [WfCmp]::Pid($pair[1]), ($r.R - $r.L), ($r.B - $r.T), $r.L, $r.T, $o.W, $o.H, $o.X, $o.Y
}
