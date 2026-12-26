. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
if (-not ('WfChild' -as [type])) {
  Add-Type -TypeDefinition @"
using System; using System.Text; using System.Runtime.InteropServices;
public class WfChild {
  public delegate bool Proc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumChildWindows(IntPtr p, Proc f, IntPtr l);
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  public static string Cls(IntPtr h) { var sb = new StringBuilder(256); GetClassName(h, sb, 256); return sb.ToString(); }
  public static System.Collections.Generic.List<IntPtr> Kids(IntPtr p) { var f = new System.Collections.Generic.List<IntPtr>(); EnumChildWindows(p, delegate(IntPtr h, IntPtr l) { f.Add(h); return true; }, IntPtr.Zero); return f; }
}
"@
}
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
Send-Mouse $ex 900 830 'click' | Out-Null
Start-Sleep -Milliseconds 150
Send-Mouse $ex 500 375 'click' | Out-Null
Start-Sleep -Milliseconds 250
Send-Mouse $ex 500 375 'right' | Out-Null
Start-Sleep -Milliseconds 900
foreach ($p in (Get-Popups)) {
  $h = [System.Windows.Automation.AutomationElement]::FromHandle([IntPtr]$p)
  $c = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), 'Open with'
  $el = $h.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $c)
  if (-not $el) { continue }
  "found in $p"
  foreach ($k in [WfChild]::Kids([IntPtr]$p)) { "  child $k class $([WfChild]::Cls($k))" }
  $ec = $null
  if ($el.TryGetCurrentPattern([System.Windows.Automation.ExpandCollapsePattern]::Pattern, [ref]$ec)) { $ec.Expand(); 'expand called' }
  Start-Sleep -Milliseconds 1500
  "popups: $((@(Get-Popups)).Count)"
  foreach ($q in (Get-Popups)) { $rr = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect([IntPtr]$q, [ref]$rr) | Out-Null; "  popup $q at $($rr.L),$($rr.T) $($rr.R-$rr.L)x$($rr.B-$rr.T)" }
  # try posting the move to the input site child instead
  $site = [WfChild]::Kids([IntPtr]$p) | Where-Object { [WfChild]::Cls($_) -eq 'InputSiteWindowClass' } | Select-Object -First 1
  if ($site) {
    "posting move to $site"
    $lp = [IntPtr]((53 -shl 16) -bor 174)
    [WfCmp]::PostMessage($site, 0x0200, [IntPtr]::Zero, $lp) | Out-Null
    Start-Sleep -Milliseconds 1500
    "popups after move: $((@(Get-Popups)).Count)"
  }
}
pwsh -NoProfile -File (Join-Path $script:Here 'key.ps1') -Window ex -Key Escape | Out-Null
Start-Sleep -Milliseconds 200
pwsh -NoProfile -File (Join-Path $script:Here 'key.ps1') -Window ex -Key Escape | Out-Null
