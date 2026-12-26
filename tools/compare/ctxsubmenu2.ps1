param([int]$Downs = 0, [string]$Point = '700,700', [string]$Depth = 6, [switch]$Item, [int]$WaitMs = 6000)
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
function Flyouts {
  $out = @()
  foreach ($p in (Get-Popups)) {
    $el = $null
    try { $el = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$p) } catch { continue }
    $c = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ClassNameProperty), 'MenuFlyout'
    $f = $el.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
    if ($f) { $out += $p }
  }
  return $out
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
$before = @(Flyouts).Count
Key 'Right'
$elapsed = 0
while ($elapsed -lt $WaitMs) {
  Start-Sleep -Milliseconds 250; $elapsed += 250
  if ((@(Flyouts)).Count -gt $before) { break }
}
"waited $elapsed ms, flyouts before $before now $((@(Flyouts)).Count)"
$popups = @(Get-Popups)
& (Join-Path $script:Here 'uia.ps1') -Hwnd ($popups | ForEach-Object { [int64]$_ }) -Depth $Depth
Key 'Escape'; Start-Sleep -Milliseconds 200; Key 'Escape'; Start-Sleep -Milliseconds 200
