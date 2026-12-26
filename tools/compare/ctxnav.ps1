param([string]$Point = '96,728', [int]$Depth = 4, [string]$Name = 'navdrive')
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
$xy = ($Point -split ',') | ForEach-Object { [int]$_ }
Send-Mouse $ex 900 830 'click' | Out-Null
Start-Sleep -Milliseconds 200
# The navigation tree is a DirectUI control: it takes a context-menu request, not a posted press.
$root = [System.Windows.Automation.AutomationElement]::FromHandle($ex)
$c = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::AutomationIdProperty), '100'
$tree = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
if (-not $tree) { 'navigation tree not found'; return }
$hwnd = [IntPtr]$tree.Current.NativeWindowHandle
# The point is asked for in screen coordinates.
$origin = Get-ClientOrigin $ex
$x = $origin.X + $xy[0]; $y = $origin.Y + $xy[1]
$lp = [IntPtr]((($y -band 0xFFFF) -shl 16) -bor ($x -band 0xFFFF))
[WfCmp]::PostMessage($hwnd, 0x007B, $hwnd, $lp) | Out-Null
Start-Sleep -Milliseconds 900
$popups = @(Get-Popups)
if ($popups.Count -eq 0) { 'no menu open'; return }
if ($Name) { & (Join-Path $script:Here 'menu.ps1') -Name $Name | Out-Null; "picture out/$Name-menu.png" }
& (Join-Path $script:Here 'uia.ps1') -Hwnd ($popups | ForEach-Object { [int64]$_ }) -Depth $Depth
pwsh -NoProfile -File (Join-Path $script:Here 'key.ps1') -Window ex -Key Escape | Out-Null
Start-Sleep -Milliseconds 250