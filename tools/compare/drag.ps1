param(
  [Parameter(Mandatory)][ValidateSet('ex', 'wf')][string]$Window,
  [int]$X1, [int]$Y1, [int]$X2, [int]$Y2,
  [int]$Steps = 8,
  [int]$StepMs = 25,
  [ValidateSet('left', 'right')][string]$Button = 'left',
  # Extra MK_ flags held through the gesture: ctrl, shift.
  [string[]]$Keys = @(),
  # Leave the button down at the end (to capture the gesture in flight), or only release it.
  [switch]$Hold, [switch]$ReleaseOnly,
  # Save a client capture, popups pasted in, before the button comes up: out/<Capture>.png.
  [string]$Capture = '',
  [int]$SettleMs = 120,
  [string]$Folder = ''
)
# A background drag in physical client pixels: button down at X1,Y1, moves with the button
# flag set to X2,Y2, then the button up. Posted messages only: nothing is activated and the
# real pointer does not move, so OLE drags (which read the real button) never start.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not $Folder) { $Folder = $script:DefaultFolder }
$hwnd = if ($Window -eq 'ex') { Get-ExplorerWindow $Folder } else { Get-RSExplorerWindow }
if ($hwnd -eq [IntPtr]::Zero) { throw "window $Window not found" }

$o = Get-ClientOrigin $hwnd
function Get-Target([int]$X, [int]$Y) {
  $screen = New-Object WfCmp+POINT; $screen.X = $o.X + $X; $screen.Y = $o.Y + $Y
  $target = $hwnd
  for ($depth = 0; $depth -lt 8; $depth++) {
    $local = New-Object WfCmp+POINT; $local.X = $screen.X; $local.Y = $screen.Y
    [WfCmp]::ScreenToClient($target, [ref]$local) | Out-Null
    $child = [WfCmp]::RealChildWindowFromPoint($target, $local)
    if ($child -eq [IntPtr]::Zero -or $child -eq $target) { break }
    $target = $child
  }
  return $target
}
# The whole gesture goes to the window under its first point, as a captured mouse would.
$target = Get-Target $X1 $Y1
function Get-LParam([int]$X, [int]$Y) {
  $pt = New-Object WfCmp+POINT; $pt.X = $o.X + $X; $pt.Y = $o.Y + $Y
  [WfCmp]::ScreenToClient($target, [ref]$pt) | Out-Null
  return [IntPtr]((($pt.Y -band 0xFFFF) -shl 16) -bor ($pt.X -band 0xFFFF))
}
$mk = 0
if ($Keys -contains 'ctrl') { $mk = $mk -bor 0x8 }
if ($Keys -contains 'shift') { $mk = $mk -bor 0x4 }
$buttonFlag = if ($Button -eq 'left') { 0x1 } else { 0x2 }
$down = if ($Button -eq 'left') { 0x0201 } else { 0x0204 }
$up = if ($Button -eq 'left') { 0x0202 } else { 0x0205 }

if (-not $ReleaseOnly) {
  [WfCmp]::PostMessage($target, 0x0200, [IntPtr]$mk, (Get-LParam $X1 $Y1)) | Out-Null
  Start-Sleep -Milliseconds 20
  [WfCmp]::PostMessage($target, $down, [IntPtr]($buttonFlag -bor $mk), (Get-LParam $X1 $Y1)) | Out-Null
  Start-Sleep -Milliseconds 40
  for ($i = 1; $i -le $Steps; $i++) {
    $x = [int]($X1 + ($X2 - $X1) * $i / $Steps)
    $y = [int]($Y1 + ($Y2 - $Y1) * $i / $Steps)
    [WfCmp]::PostMessage($target, 0x0200, [IntPtr]($buttonFlag -bor $mk), (Get-LParam $x $y)) | Out-Null
    Start-Sleep -Milliseconds $StepMs
  }
  Start-Sleep -Milliseconds $SettleMs
}
if ($Capture) {
  $bmp = Get-ClientBitmap $hwnd (Get-ExplorerPopups $hwnd)
  $path = Join-Path $script:Out "$Capture.png"
  $bmp.Save($path, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
  "captured $path"
}
if (-not $Hold) {
  [WfCmp]::PostMessage($target, $up, [IntPtr]$mk, (Get-LParam $X2 $Y2)) | Out-Null
}
"drag $Button $X1,$Y1 -> $X2,$Y2 on $Window (hwnd $target, class $([WfCmp]::Cls($target)))"