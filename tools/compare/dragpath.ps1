param(
  [ValidateSet('ex', 'wf')][string]$Window = 'wf',
  [int]$X1, [int]$Y1,
  # Points to walk through, semicolon-separated: "x,y" or "x,y,name" to capture there as
  # out/<name>.png. WF_WALK sets it too, so no quoting maze on a command line.
  [string]$Walk = '',
  [string[]]$Keys = @(),
  [int]$Steps = 6,
  [int]$StepMs = 40,
  [ValidateSet('left', 'right')][string]$Button = 'left',
  [switch]$Hold,
  [int]$SettleMs = 150
)
# A background drag that walks a path of points, capturing the window at named ones, so a drag's
# follow-the-pointer feedback (the tip, the highlighted folder) can be seen mid-flight. Posted
# messages only: nothing is activated and the real pointer never moves.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not $Walk) { $Walk = $env:WF_WALK }
if (-not $Walk) { throw 'no points to walk: give -Walk or WF_WALK' }
$hwnd = if ($Window -eq 'ex') { Get-ExplorerWindow $script:DefaultFolder } else { Get-RSExplorerWindow }
if ($hwnd -eq [IntPtr]::Zero) { throw "window $Window not found" }
$o = Get-ClientOrigin $hwnd
function Get-LParam([int]$X, [int]$Y) {
  $pt = New-Object WfCmp+POINT; $pt.X = $o.X + $X; $pt.Y = $o.Y + $Y
  [WfCmp]::ScreenToClient($hwnd, [ref]$pt) | Out-Null
  return [IntPtr]((($pt.Y -band 0xFFFF) -shl 16) -bor ($pt.X -band 0xFFFF))
}
function Post-Mouse([int]$Message, [int]$Keys, [int]$X, [int]$Y) {
  [WfCmp]::PostMessage($hwnd, $Message, [IntPtr]$Keys, (Get-LParam $X $Y)) | Out-Null
}
$mk = if ($Button -eq 'right') { 2 } else { 0 }
if ($Keys -contains 'ctrl') { $mk = $mk -bor 0x8 }
if ($Keys -contains 'shift') { $mk = $mk -bor 0x4 }
$at = @($X1, $Y1)
Post-Mouse 0x0200 0 $X1 $Y1
Start-Sleep -Milliseconds 20
if ($Button -eq 'right') { Post-Mouse 0x0204 $mk $X1 $Y1 } else { Post-Mouse 0x0201 (1 -bor $mk) $X1 $Y1 }
Start-Sleep -Milliseconds 40
$moves = 0
foreach ($point in $Walk.Split(';')) {
  $parts = $point.Split(',')
  $x = [int]$parts[0]; $y = [int]$parts[1]
  $name = if ($parts.Count -gt 2) { $parts[2] } else { '' }
  for ($i = 1; $i -le $Steps; $i++) {
    $mx = [int]($at[0] + ($x - $at[0]) * $i / $Steps)
    $my = [int]($at[1] + ($y - $at[1]) * $i / $Steps)
    if ($Button -eq 'right') { Post-Mouse 0x0200 $mk $mx $my } else { Post-Mouse 0x0200 ($mk -bor 1) $mx $my }
    Start-Sleep -Milliseconds $StepMs
  }
  $at = @($x, $y)
  $moves++
  if ($name) {
    Start-Sleep -Milliseconds $SettleMs
    $bmp = Get-ClientBitmap $hwnd
    $file = Join-Path $script:Out "$name.png"
    $bmp.Save($file, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
    "captured $file"
  }
}
if (-not $Hold) {
  if ($Button -eq 'right') { Post-Mouse 0x0205 0 $at[0] $at[1] } else { Post-Mouse 0x0202 $mk $at[0] $at[1] }
}
"drag from $X1,$Y1 through $moves point(s) on $Window"
