param([int]$Keep = 1)
# Closes tabs with their own Close Tab buttons, posted, until Keep remain: the way the user gets
# the strip back to a known count without touching the keyboard.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
$hwnd = Get-RSExplorerWindow
if ($hwnd -eq [IntPtr]::Zero) { throw 'rsexplorer window not found' }
$origin = Get-ClientOrigin $hwnd
$root = [System.Windows.Automation.AutomationElement]::FromHandle($hwnd)
$byName = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), 'Close Tab'
$byType = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::ControlTypeProperty), ([System.Windows.Automation.ControlType]::TabItem)
$tabs = 0
for ($i = 0; $i -lt 40; $i++) {
  $tabs = $root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $byType).Count
  if ($tabs -le $Keep) { break }
  $buttons = @($root.FindAll([System.Windows.Automation.TreeScope]::Descendants, $byName) | Sort-Object { $_.Current.BoundingRectangle.X })
  if ($buttons.Count -eq 0) { throw 'no Close Tab button on any tab' }
  $r = $buttons[-1].Current.BoundingRectangle
  Send-Mouse $hwnd ([int](($r.X + $r.Width / 2) - $origin.X)) ([int](($r.Y + $r.Height / 2) - $origin.Y)) 'click' | Out-Null
  Start-Sleep -Milliseconds 500
}
Reset-Input | Out-Null
"$tabs tabs"