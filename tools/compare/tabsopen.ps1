param([int]$Count = 8)
# Leaves this instance's RSExplorer showing Count tabs, by posting clicks on the caption's Add New
# Tab button. Nothing is activated: the button is found through UI Automation and clicked with
# posted messages, so the strip grows in the background like it does for the user.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
$hwnd = Get-RSExplorerWindow
if ($hwnd -eq [IntPtr]::Zero) { throw 'rsexplorer window not found' }
$origin = Get-ClientOrigin $hwnd
$root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
$byName = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), 'Add New Tab'
$byType = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ControlTypeProperty), ([System.Windows.Automation.ControlType]::TabItem)
$tabs = 0
for ($i = 0; $i -lt 40; $i++) {
  $tabs = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $byType).Count
  if ($tabs -ge $Count) { break }
  $button = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $byName)
  if (-not $button) { throw 'no Add New Tab button on the caption' }
  $r = $button.Current.BoundingRectangle
  $x = [int](($r.X + $r.Width / 2) - $origin.X)
  $y = [int](($r.Y + $r.Height / 2) - $origin.Y)
  Send-Mouse $hwnd $x $y 'click' | Out-Null
  Start-Sleep -Milliseconds 800
}
Reset-Input | Out-Null
"$tabs tabs"