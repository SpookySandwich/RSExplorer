param(
  [int]$Downs = 0,
  [string]$Point = '700,700',
  [string]$Name = '',
  [int]$Depth = 6,
  [switch]$Item
)
# Opens Explorer's Windows 11 menu on empty space (or, with -Item, on the item at -Point), presses
# Down -Downs times, opens the row's submenu with Right, then prints the UI Automation tree of
# every popup and saves a picture of them. Nothing is ever invoked.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$ex = Get-ExplorerWindow $script:DefaultFolder
$exPid = [WfCmp]::Pid($ex)
function Get-Popups {
  $found = @()
  foreach ($w in [WfCmp]::All()) {
    if (-not [WfCmp]::IsWindowVisible($w) -or [WfCmp]::Title($w) -ne 'PopupHost') { continue }
    if ([WfCmp]::Pid($w) -ne $exPid) { continue }
    $found += $w
  }
  return $found
}
function Key([string]$k) { pwsh -NoProfile -File (Join-Path $script:Here 'key.ps1') -Window ex -Key $k | Out-Null }
$xy = ($Point -split ',') | ForEach-Object { [int]$_ }
Send-Mouse $ex 900 830 'click' | Out-Null
Start-Sleep -Milliseconds 150
if ($Item) { Send-Mouse $ex $xy[0] $xy[1] 'click' | Out-Null; Start-Sleep -Milliseconds 250 }
Send-Mouse $ex $xy[0] $xy[1] 'right' | Out-Null
Start-Sleep -Milliseconds 800
for ($i = 0; $i -lt $Downs; $i++) { Key 'Down'; Start-Sleep -Milliseconds 120 }
Start-Sleep -Milliseconds 200
Key 'Right'
Start-Sleep -Milliseconds 700
$popups = @(Get-Popups)
if ($popups.Count -eq 0) { 'no menu open'; return }
if ($Name) { & (Join-Path $script:Here 'menu.ps1') -Name $Name | Out-Null; "picture out/$Name-menu.png" }
& (Join-Path $script:Here 'uia.ps1') -Hwnd ($popups | ForEach-Object { [int64]$_ }) -Depth $Depth
Key 'Escape'
Start-Sleep -Milliseconds 200
Key 'Escape'
Start-Sleep -Milliseconds 200
