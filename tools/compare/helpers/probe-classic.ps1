param([ValidateSet('file','background','folder')][string]$Kind = 'file', [string]$Point = '500,375')
# Opens Explorer's classic Win32 menu (Show more options) in the background, saves it as
# out/classic-<Kind>-menu.png, then closes it.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$ex = Get-ExplorerWindow $script:DefaultFolder
Send-Mouse $ex 900 830 'click' | Out-Null
Start-Sleep -Milliseconds 200
$xy = ($Point -split ',') | ForEach-Object { [int]$_ }
if ($Kind -ne 'background') {
  Send-Mouse $ex $xy[0] $xy[1] 'click' | Out-Null
  Start-Sleep -Milliseconds 200
}
Send-Mouse $ex $xy[0] $xy[1] 'right' | Out-Null
Start-Sleep -Milliseconds 500
$done = $false
foreach ($p in (Get-ExplorerPopups $ex)) {
  $h = [System.Windows.Automation.AutomationElement]::FromHandle($p)
  $c = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), 'Show more options'
  $el = $h.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
  if ($el) { $el.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); $done = $true; break }
}
if (-not $done) { 'no Show more options item'; return }
Start-Sleep -Milliseconds 900
$menus = @()
foreach ($w in [WfCmp]::All()) {
  if ([WfCmp]::IsWindowVisible($w) -and [WfCmp]::Cls($w) -eq '#32768' -and ($script:ExplorerPids -contains [WfCmp]::Pid($w))) { $menus += $w }
}
if ($menus.Count -eq 0) { 'classic menu did not open'; return }
foreach ($m in $menus) {
  $r = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect($m, [ref]$r) | Out-Null
  "classic menu $m at $($r.L),$($r.T) $($r.R - $r.L)x$($r.B - $r.T)"
}
& (Join-Path $script:Here 'menu.ps1') -Name "classic-$Kind" -Classic
pwsh -NoProfile -File (Join-Path $script:Here 'key.ps1') -Window ex -Key Escape | Out-Null
Start-Sleep -Milliseconds 300
Send-Mouse $ex 900 830 'click' | Out-Null
