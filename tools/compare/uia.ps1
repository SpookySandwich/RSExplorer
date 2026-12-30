param([Parameter(Mandatory)][int64[]]$Hwnd, [int]$Depth = 12)
# Prints the UI Automation tree of windows (control type, name, automation id, bounds
# relative to the window's top-left), for reading a menu's exact rows and metrics.
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
function Walk($el, $depth, $ox, $oy, $max) {
  $c = $el.Current
  $r = $c.BoundingRectangle
  $pat = @(); foreach ($p in $el.GetSupportedPatterns()) { $pat += ($p.ProgrammaticName -replace 'PatternIdentifiers.Pattern','') }
  $rect = if ($r.IsEmpty) { 'empty' } else { '{0},{1} {2}x{3}' -f ($r.X - $ox), ($r.Y - $oy), $r.Width, $r.Height }
  '{0}{1} "{2}" id={3} class={4} [{5}] en={6} key={7} acc={8} {9}' -f ('  ' * $depth), ($c.ControlType.ProgrammaticName -replace 'ControlType.',''), $c.Name, $c.AutomationId, $c.ClassName, $rect, $c.IsEnabled, $c.AcceleratorKey, $c.AccessKey, ($pat -join ',')
  if ($depth -ge $max) { return }
  $w = [System.Windows.Automation.TreeWalker]::RawViewWalker
  $ch = $w.GetFirstChild($el)
  while ($ch) { Walk $ch ($depth + 1) $ox $oy $max; $ch = $w.GetNextSibling($ch) }
}
foreach ($h in $Hwnd) {
  $r = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect([IntPtr]$h, [ref]$r) | Out-Null
  "== window $h at $($r.L),$($r.T) $($r.R - $r.L)x$($r.B - $r.T)"
  Walk ([System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$h)) 0 $r.L $r.T $Depth
}
