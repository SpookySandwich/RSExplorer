param([string]$Point = '', [ValidateSet('file','folder','two','background','showmore-file','showmore-background','navdesktop','navthispc','drive')][string]$Kind = 'file')
# Opens one of Explorer's context menus in the background, saves its popups as out/<Kind>-menu.png
# and its UI Automation tree as out/<Kind>-tree.txt, then closes it again.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
$ex = Get-ExplorerWindow $script:DefaultFolder
if ($ex -eq [IntPtr]::Zero) { throw 'explorer window not found' }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes

function Centre([string]$name) {
  $root = [System.Windows.Automation.AutomationElement]::FromHandle($ex)
  $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $name
  $el = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
  if (-not $el) { throw "element '$name' not found" }
  $r = $el.Current.BoundingRectangle
  $o = Get-ClientOrigin $ex
  return @([int]($r.X + $r.Width / 2 - $o.X), [int]($r.Y + $r.Height / 2 - $o.Y))
}

function Close-Menus {
  Send-Mouse $ex 900 830 'click' | Out-Null
  Start-Sleep -Milliseconds 250
}

Close-Menus
$popups = @()
switch ($Kind) {
  { $_ -in 'file', 'folder', 'two', 'showmore-file' } {
    $names = if ($Kind -in 'file', 'showmore-file') { @('notes.txt') } elseif ($Kind -eq 'folder') { @('Alpha folder') } else { @('cover.png', 'notes.txt') }
    $first = if ($Point) { ($Point -split ',') | ForEach-Object { [int]$_ } } else { Centre $names[0] }
    Send-Mouse $ex $first[0] $first[1] 'click' | Out-Null
    Start-Sleep -Milliseconds 200
    if ($names.Count -gt 1) {
      $root = [System.Windows.Automation.AutomationElement]::FromHandle($ex)
      $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $names[1]
      $el = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
      $pattern = $el.GetCurrentPattern([System.Windows.Automation.SelectionItemPattern]::Pattern)
      $pattern.AddToSelection()
      Start-Sleep -Milliseconds 200
    }
    Send-Mouse $ex $first[0] $first[1] 'right' | Out-Null
    Start-Sleep -Milliseconds 500
  }
  { $_ -in 'background', 'showmore-background' } {
    Send-Mouse $ex 900 830 'right' | Out-Null
    Start-Sleep -Milliseconds 500
  }
  { $_ -in 'navdesktop', 'navthispc', 'drive' } {
    $label = if ($Kind -eq 'navdesktop') { 'Desktop (pinned)' } elseif ($Kind -eq 'navthispc') { 'This PC' } else { 'DATA (D:)' }
    $root = [System.Windows.Automation.AutomationElement]::FromHandle($ex)
    $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), $label
    $el = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
    if (-not $el) { throw "pane row '$label' not found" }
    $r = $el.Current.BoundingRectangle
    $o = Get-ClientOrigin $ex
    $x = [int]($r.X + $r.Width / 2); $y = [int]($r.Y + $r.Height / 2)
    # WM_CONTEXTMENU to the navigation pane's tree, with the row's screen point.
    $tree = $null
    $walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
    $host_ = $root.FindFirst([System.Windows.Automation.TreeScope]::Descendants, (New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::AutomationIdProperty), '100'))
    $tree = $host_
    if (-not $tree) { throw 'navigation tree not found' }
    $hwnd = [IntPtr]$tree.Current.NativeWindowHandle
    $lp = [IntPtr]((($y -band 0xFFFF) -shl 16) -bor ($x -band 0xFFFF))
    [WfCmp]::PostMessage($hwnd, 0x007B, $hwnd, $lp) | Out-Null
    Start-Sleep -Milliseconds 600
  }
}
$popups = @(Get-ExplorerPopups $ex)
if ($Kind -like 'showmore-*') {
  # 'Show more options' opens the classic Win32 menu, built from the item's IContextMenu.
  $root = [System.Windows.Automation.AutomationElement]::FromHandle($ex)
  foreach ($p in $popups) {
    $host_ = [System.Windows.Automation.AutomationElement]::FromHandle($p)
    $cond = New-Object System.Windows.Automation.PropertyCondition ([System.Windows.Automation.AutomationElement]::NameProperty), 'Show more options'
    $el = $host_.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $cond)
    if ($el) { $el.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke(); break }
  }
  Start-Sleep -Milliseconds 900
  $popups = @()
  foreach ($w in [WfCmp]::All()) {
    if ([WfCmp]::IsWindowVisible($w) -and [WfCmp]::Cls($w) -eq '#32768' -and ($script:ExplorerPids -contains [WfCmp]::Pid($w))) { $popups += $w }
  }
}
if ($popups.Count -eq 0) { "no menu opened for $Kind"; return }
& (Join-Path $script:Here 'menu.ps1') -Name $Kind
$treeFile = Join-Path $script:Out "$Kind-tree.txt"
& (Join-Path $script:Here 'uia.ps1') -Hwnd ($popups | ForEach-Object { [int64]$_ }) -Depth 6 *> $treeFile
"tree in $treeFile"
Close-Menus