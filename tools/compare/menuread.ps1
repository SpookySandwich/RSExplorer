param([ValidateSet('file','background','folder','drive')][string]$Kind = 'file', [string]$Point = '500,375', [int]$Depth = 2)
# Reads the classic Win32 menu Explorer shows for Show more options: opens it in the background,
# walks its HMENU (labels, separators, submenus, greyed and default items), then closes it.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
if (-not ('WfMenu' -as [type])) {
  Add-Type -TypeDefinition @'
using System; using System.Text; using System.Runtime.InteropServices;
public class WfMenu {
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetMenuStringW(IntPtr m, uint id, StringBuilder s, int n, uint flags);
  [DllImport("user32.dll")] public static extern int GetMenuItemCount(IntPtr m);
  [DllImport("user32.dll")] public static extern uint GetMenuState(IntPtr m, uint id, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr GetSubMenu(IntPtr m, int pos);
  [DllImport("user32.dll")] public static extern uint GetMenuDefaultItem(IntPtr m, uint bypos, uint flags);
}
'@
}
$ex = Get-ExplorerWindow $script:DefaultFolder
Send-Mouse $ex 900 830 'click' | Out-Null
Start-Sleep -Milliseconds 200
$xy = ($Point -split ',') | ForEach-Object { [int]$_ }
if ($Kind -ne 'background') { Send-Mouse $ex $xy[0] $xy[1] 'click' | Out-Null; Start-Sleep -Milliseconds 200 }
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
function Dump([IntPtr]$m, [int]$depth) {
  if ($depth -gt $Depth) { return }
  $count = [WfMenu]::GetMenuItemCount($m)
  $sb = New-Object System.Text.StringBuilder 512
  for ($i = 0; $i -lt $count; $i++) {
    $state = [WfMenu]::GetMenuState($m, [uint32]$i, 0x400)
    [void]$sb.Clear()
    [WfMenu]::GetMenuStringW($m, [uint32]$i, $sb, 512, 0x400) | Out-Null
    $label = $sb.ToString() -replace [string][char]9, ' | '
    $flags = @()
    if ($state -band 0x0800) { $flags += 'SEPARATOR' }
    if ($state -band 0x0003) { $flags += 'GREYED' }
    if ($state -band 0x0004) { $flags += 'CHECKED' }
    if ($state -band 0x0020) { $flags += 'BOLD' }
    $sub = [WfMenu]::GetSubMenu($m, $i)
    if ($sub -ne [IntPtr]::Zero) { $flags += 'SUB' }
    '{0}{1}: "{2}" [{3}]' -f ('  ' * $depth), $i, $label, ($flags -join ',')
    if ($sub -ne [IntPtr]::Zero) { Dump $sub ($depth + 1) }
  }
}
foreach ($m in $menus) {
  $hmenu = [WfMenu]::SendMessage($m, 0x01E1, [IntPtr]::Zero, [IntPtr]::Zero)
  "== classic menu $m hmenu $hmenu default $([WfMenu]::GetMenuDefaultItem($hmenu, 0, 0x2))"
  Dump $hmenu 0
}
pwsh -NoProfile -File (Join-Path $script:Here 'key.ps1') -Window ex -Key Escape | Out-Null
Start-Sleep -Milliseconds 300
Send-Mouse $ex 900 830 'click' | Out-Null
