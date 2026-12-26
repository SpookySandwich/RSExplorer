param(
  [ValidateSet('file','background','folder','two','navthispc','navdrive','navfolder')][string]$Kind = 'background',
  [string]$Open = '',
  [string]$Point = '700,700',
  [int]$Depth = 5,
  [string]$Name = ''
)
# Opens one of Explorer's Windows 11 menus in the background, expands the submenus named in
# -Open (comma separated, outermost first), prints their UI Automation trees and saves a
# picture of the popups as out/<Name>-menu.png. Nothing is ever invoked.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$ex = Get-ExplorerWindow $script:DefaultFolder
if ($ex -eq [IntPtr]::Zero -and $env:WF_EXPLORER_HWND) { $ex = [IntPtr][int64]$env:WF_EXPLORER_HWND }
$exPid = [WfCmp]::Pid($ex)

# Windows 11 menus live in PopupHost windows owned by Explorer's XAML host, not by the window
# itself, so they are found by the process of the Explorer window this agent works with.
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
Start-Sleep -Milliseconds 150
if ($Kind -ne 'background') {
  Send-Mouse $ex $xy[0] $xy[1] 'click' | Out-Null
  Start-Sleep -Milliseconds 200
}
Send-Mouse $ex $xy[0] $xy[1] 'right' | Out-Null
Start-Sleep -Milliseconds 700

function Find-MenuItem([string]$label) {
  foreach ($p in (Get-Popups)) {
    $h = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$p)
    $c = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $label
    $el = $h.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
    if ($el) { return $el }
  }
  return $null
}

foreach ($label in ($Open -split ',' | Where-Object { $_ })) {
  $el = Find-MenuItem $label
  if (-not $el) { "no menu item named '$label'"; break }
  $pattern = $null
  if ($el.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$pattern)) {
    $pattern.Expand()
  } elseif ($el.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
    $pattern.Invoke()
  } else { "no pattern on '$label'" }
  Start-Sleep -Milliseconds 700
}

$popups = @(Get-Popups)
if ($popups.Count -eq 0) { 'no menu open'; return }
if ($Name) {
  & (Join-Path $script:Here 'menu.ps1') -Name $Name | Out-Null
  "picture out/$Name-menu.png"
}
foreach ($p in $popups) {
  $r = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect([IntPtr]$p, [ref]$r) | Out-Null
  "== popup $p at $($r.L),$($r.T) $($r.R - $r.L)x$($r.B - $r.T)"
}
& (Join-Path $script:Here 'uia.ps1') -Hwnd ($popups | ForEach-Object { [int64]$_ }) -Depth $Depth
pwsh -NoProfile -File (Join-Path $script:Here 'key.ps1') -Window ex -Key Escape | Out-Null
Start-Sleep -Milliseconds 250
