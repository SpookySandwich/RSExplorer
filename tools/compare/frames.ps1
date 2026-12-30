param(
  [Parameter(Mandatory)][ValidateSet('ex', 'wf')][string]$Window,
  [Parameter(Mandatory)][string]$Name,
  [int]$Count = 16, [int]$IntervalMs = 0,
  [int]$X = 0, [int]$Y = 0, [int]$W = 0, [int]$H = 0,
  [int]$DelayMs = 0, [string]$Folder = '',
  # Optional trigger, sent from inside the burst right after frame -TriggerAt, so the
  # frames before it show the resting state and the ones after show the animation.
  [ValidateSet('', 'move', 'click', 'right', 'double', 'leave')][string]$Trigger = '',
  [int]$TriggerX = 0, [int]$TriggerY = 0, [int]$TriggerAt = 2
)
# Grabs a burst of frames of one window for animation work, with PrintWindow, so the window
# may be covered and nothing is activated. Start it in the background a moment before you
# trigger the animation, or pass -DelayMs. -IntervalMs 0 grabs as fast as PrintWindow allows
# (the times are printed and written on the contact sheet). X/Y/W/H crop the client area, in
# physical pixels.
#
# PowerShell names are not case-sensitive: $W/$H are the crop size, so the window handle is
# $hwnd, never $h.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not $Folder) { $Folder = $script:DefaultFolder }
$hwnd = if ($Window -eq 'ex') { Get-ExplorerWindow $Folder } else { Get-RSExplorerWindow }
if ($hwnd -eq [IntPtr]::Zero) { throw "window $Window not found" }
$origin = Get-ClientOrigin $hwnd
if ($W -le 0) { $W = $origin.W - $X }
if ($H -le 0) { $H = $origin.H - $Y }
$rect = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect($hwnd, [ref]$rect) | Out-Null
[int]$fullW = $rect.R - $rect.L; [int]$fullH = $rect.B - $rect.T
# No alpha channel: PrintWindow leaves alpha at 0, which an ARGB bitmap would treat as
# transparent.
$full = New-Object System.Drawing.Bitmap $fullW, $fullH, ([System.Drawing.Imaging.PixelFormat]::Format32bppRgb)
[int]$srcX = $origin.X - $rect.L + $X; [int]$srcY = $origin.Y - $rect.T + $Y
[int]$cropW = [Math]::Min($W, $fullW - $srcX); [int]$cropH = [Math]::Min($H, $fullH - $srcY)
if ($DelayMs -gt 0) { Start-Sleep -Milliseconds $DelayMs }
$frames = New-Object System.Collections.Generic.List[System.Drawing.Bitmap]
$times = @()
$clock = [System.Diagnostics.Stopwatch]::StartNew()
for ($i = 0; $i -lt $Count; $i++) {
  $g = [System.Drawing.Graphics]::FromImage($full)
  $hdc = $g.GetHdc(); [WfCmp]::PrintWindow($hwnd, $hdc, 2) | Out-Null; $g.ReleaseHdc($hdc); $g.Dispose()
  $times += $clock.ElapsedMilliseconds
  # Drawn rather than cloned: Bitmap.Clone into another pixel format comes back black.
  $crop = New-Object System.Drawing.Bitmap $cropW, $cropH, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
  $kg = [System.Drawing.Graphics]::FromImage($crop)
  $kg.DrawImage($full, (New-Object System.Drawing.Rectangle 0, 0, $cropW, $cropH), (New-Object System.Drawing.Rectangle $srcX, $srcY, $cropW, $cropH), [System.Drawing.GraphicsUnit]::Pixel)
  # Explorer's flyouts live in popup windows of their own; paste whichever exist now.
  if ($Window -eq 'ex') {
    foreach ($p in (Get-ExplorerPopups $hwnd)) {
      $pop = Get-WindowBitmap $p
      $keys = New-Object System.Drawing.Imaging.ImageAttributes
      $keys.SetColorKey([System.Drawing.Color]::FromArgb(0, 0, 0), [System.Drawing.Color]::FromArgb(0, 0, 0))
      $dst = New-Object System.Drawing.Rectangle ($pop.X - $origin.X - $X), ($pop.Y - $origin.Y - $Y), $pop.Bitmap.Width, $pop.Bitmap.Height
      $kg.DrawImage($pop.Bitmap, $dst, 0, 0, $pop.Bitmap.Width, $pop.Bitmap.Height, [System.Drawing.GraphicsUnit]::Pixel, $keys)
      $pop.Bitmap.Dispose()
    }
  }
  $kg.Dispose()
  $frames.Add($crop)
  if ($Trigger -and $i -eq $TriggerAt) {
    Send-Mouse $hwnd $TriggerX $TriggerY $Trigger | Out-Null
    $times += $clock.ElapsedMilliseconds
    $triggerTime = $times[-1]
    $times = $times[0..($times.Count - 2)]
  }
  if ($IntervalMs -gt 0) {
    $next = ($i + 1) * $IntervalMs
    while ($clock.ElapsedMilliseconds -lt $next) { Start-Sleep -Milliseconds 1 }
  }
}
$full.Dispose()
for ($i = 0; $i -lt $frames.Count; $i++) {
  $frames[$i].Save((Join-Path $script:Out ('{0}-{1}-{2:D2}.png' -f $Name, $Window, $i)), [System.Drawing.Imaging.ImageFormat]::Png)
}
# Contact sheet: frames in a row-major grid, each labelled with its time since the burst began.
# Large crops are drawn at half size on the sheet; the full-size frames are saved alongside.
$cols = [Math]::Min(4, $frames.Count); $rows = [Math]::Ceiling($frames.Count / $cols)
$fw = $cropW; $fh = $cropH
if ($cropW * $cols -gt 2400) { $fw = [int]($cropW / 2); $fh = [int]($cropH / 2) }
$sheet = New-Object System.Drawing.Bitmap ($fw * $cols), (($fh + 24) * $rows)
$g = [System.Drawing.Graphics]::FromImage($sheet)
$g.Clear([System.Drawing.Color]::FromArgb(255, 0, 160, 255))
$font = New-Object System.Drawing.Font('Segoe UI', 16, [System.Drawing.GraphicsUnit]::Pixel)
for ($i = 0; $i -lt $frames.Count; $i++) {
  $cx = ($i % $cols) * $fw; $cy = [Math]::Floor($i / $cols) * ($fh + 24)
  $g.DrawString(('#{0}  {1} ms' -f $i, $times[$i]), $font, [System.Drawing.Brushes]::Black, $cx + 4, $cy + 2)
  $g.DrawImage($frames[$i], $cx, $cy + 24, $fw, $fh)
  $frames[$i].Dispose()
}
$g.Dispose()
$path = Join-Path $script:Out "$Name-$Window-sheet.png"
$sheet.Save($path, [System.Drawing.Imaging.ImageFormat]::Png); $sheet.Dispose()
Reset-Input | Out-Null
$note = if ($Trigger) { "; $Trigger sent at $triggerTime ms (after frame $TriggerAt)" } else { '' }
"wrote $($frames.Count) frames and $path; frame times (ms): $($times -join ', ')$note"
