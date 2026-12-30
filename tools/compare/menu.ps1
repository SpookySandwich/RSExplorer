param([Parameter(Mandatory)][string]$Name, [string]$Folder = '', [switch]$Classic)
# Captures the menu Explorer has open for this agent's Explorer window: its XAML popups
# (PopupHost windows), or with -Classic the Win32 menu windows (#32768) of Explorer's process.
# The test window is parked off every monitor, and Windows moves a menu opened there onto the
# nearest monitor, so a menu's place says nothing; the popups are saved on their own, laid out
# as they sit relative to each other, as out/<Name>-menu.png. Nothing is activated.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not $Folder) { $Folder = $script:DefaultFolder }
$ex = Get-ExplorerWindow $Folder
if ($ex -eq [IntPtr]::Zero -and $env:WF_EXPLORER_HWND) { $ex = [IntPtr][int64]$env:WF_EXPLORER_HWND }
$popups = @()
if ($Classic) {
  foreach ($w in [WfCmp]::All()) {
    if ([WfCmp]::IsWindowVisible($w) -and [WfCmp]::Cls($w) -eq '#32768' -and ($script:ExplorerPids -contains [WfCmp]::Pid($w))) { $popups += $w }
  }
} else { $popups = @(Get-ExplorerPopups $ex) }
if ($popups.Count -eq 0) { "no menu open"; return }
$shots = @(); $l = [int]::MaxValue; $t = [int]::MaxValue; $r = [int]::MinValue; $b = [int]::MinValue
foreach ($p in $popups) {
  $s = Get-WindowBitmap $p
  $shots += $s
  $l = [Math]::Min($l, $s.X); $t = [Math]::Min($t, $s.Y)
  $r = [Math]::Max($r, $s.X + $s.Bitmap.Width); $b = [Math]::Max($b, $s.Y + $s.Bitmap.Height)
  "popup $p at $($s.X),$($s.Y) $($s.Bitmap.Width)x$($s.Bitmap.Height)"
}
$sheet = New-Object System.Drawing.Bitmap ($r - $l), ($b - $t), ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
$g = [System.Drawing.Graphics]::FromImage($sheet)
# Largest first, so a strip or a tooltip that sits over the list is drawn over it.
foreach ($s in ($shots | Sort-Object { -($_.Bitmap.Width * $_.Bitmap.Height) })) {
  $keys = New-Object System.Drawing.Imaging.ImageAttributes
  $keys.SetColorKey([System.Drawing.Color]::FromArgb(0, 0, 0), [System.Drawing.Color]::FromArgb(0, 0, 0))
  $dst = New-Object System.Drawing.Rectangle ($s.X - $l), ($s.Y - $t), $s.Bitmap.Width, $s.Bitmap.Height
  $g.DrawImage($s.Bitmap, $dst, 0, 0, $s.Bitmap.Width, $s.Bitmap.Height, [System.Drawing.GraphicsUnit]::Pixel, $keys)
  $s.Bitmap.Dispose()
}
$g.Dispose()
$path = Join-Path $script:Out "$Name-menu.png"
$sheet.Save($path, [System.Drawing.Imaging.ImageFormat]::Png); $sheet.Dispose()
"wrote $path ($($r - $l) x $($b - $t)), origin on screen $l,$t"
