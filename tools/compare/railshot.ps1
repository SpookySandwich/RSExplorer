param([Parameter(Mandatory)][string]$Name, [string]$Ref = '', [int]$X = 0, [int]$Y = 0, [int]$W = 0, [int]$H = 0, [double]$Zoom = 1)
# Captures this instance's RSExplorer client, crops one region and, when a reference still of
# Explorer at 200% is given, puts the two side by side with a red diff of the third.
# For sessions where no Explorer window of the user's own may be opened.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')

$wf = Get-RSExplorerWindow
if ($wf -eq [IntPtr]::Zero) { throw 'rsexplorer window missing (run place.ps1)' }
$wfBmp = Get-ClientBitmap $wf
if ($W -le 0) { $W = $wfBmp.Width - $X }
if ($H -le 0) { $H = $wfBmp.Height - $Y }

function Crop-Region($bmp, [int]$x, [int]$y, [int]$w, [int]$h) {
  $c = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
  $g = [System.Drawing.Graphics]::FromImage($c)
  $g.DrawImage($bmp, (New-Object System.Drawing.Rectangle 0, 0, $w, $h), (New-Object System.Drawing.Rectangle $x, $y, $w, $h), [System.Drawing.GraphicsUnit]::Pixel)
  $g.Dispose()
  return $c
}
function Scale-Bitmap($bmp, [double]$f) {
  $w = [int][Math]::Round($bmp.Width * $f); $h = [int][Math]::Round($bmp.Height * $f)
  $c = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
  $g = [System.Drawing.Graphics]::FromImage($c)
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
  $g.DrawImage($bmp, 0, 0, $w, $h)
  $g.Dispose()
  return $c
}

$wfCrop = Crop-Region $wfBmp $X $Y $W $H
$wfCrop.Save((Join-Path $script:Out "$Name-wf.png"), [System.Drawing.Imaging.ImageFormat]::Png)

$parts = @()
$labels = @()
if ($Ref) {
  $refPath = if ([System.IO.Path]::IsPathRooted($Ref)) { $Ref } else { Join-Path $script:Main "tools\compare\out\reference\$Ref" }
  $refImg = [System.Drawing.Image]::FromFile($refPath)
  # The reference library is 200%; halve it to points, then take the same region.
  $refHalf = Scale-Bitmap $refImg 0.5
  $refImg.Dispose()
  $refCrop = Crop-Region $refHalf $X $Y $W $H
  $refHalf.Dispose()
  $refCrop.Save((Join-Path $script:Out "$Name-ref.png"), [System.Drawing.Imaging.ImageFormat]::Png)
  # A red diff of the two, for the spot rather than the verdict.
  $exBmp = Join-Path $script:Out "$Name-ex.bmp"; $wfBmpPath = Join-Path $script:Out "$Name-wf.bmp"
  $refCrop.Save($exBmp, [System.Drawing.Imaging.ImageFormat]::Bmp)
  $wfCrop.Save($wfBmpPath, [System.Drawing.Imaging.ImageFormat]::Bmp)
  $diffBmp = Join-Path $script:Out "$Name-diff.bmp"
  & $script:Diff strict $exBmp $wfBmpPath $diffBmp 0 64 | Select-Object -First 1
  $d = [System.Drawing.Image]::FromFile($diffBmp)
  $diffCrop = Crop-Region $d 0 0 $w $h
  $d.Dispose()
  $diffCrop.Save((Join-Path $script:Out "$Name-diff.png"), [System.Drawing.Imaging.ImageFormat]::Png)
  $parts = @($refCrop, $wfCrop, $diffCrop)
  $labels = @('Explorer', 'RSExplorer', 'diff')
} else {
  $parts = @($wfCrop)
  $labels = @('RSExplorer')
}

# One sheet: the parts side by side, at the zoom asked for, each under its name.
$gap = 8
$zw = [int]($W * $Zoom); $zh = [int]($H * $Zoom)
$sheetW = $parts.Count * $zw + ($parts.Count + 1) * $gap
$sheetH = $zh + 2 * $gap + 18
$sheet = New-Object System.Drawing.Bitmap $sheetW, $sheetH, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
$sg = [System.Drawing.Graphics]::FromImage($sheet)
$sg.Clear([System.Drawing.Color]::FromArgb(32, 32, 32))
$sg.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
$sg.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
$font = New-Object System.Drawing.Font 'Segoe UI', 11
$i = 0
foreach ($p in $parts) {
  $x0 = $gap + $i * ($zw + $gap)
  $sg.DrawImage($p, $x0, $gap, $zw, $zh)
  $sg.DrawString($labels[$i], $font, [System.Drawing.Brushes]::White, $x0, ($gap + $zh + 1))
  $p.Dispose()
  $i++
}
$sg.Dispose()
$sheet.Save((Join-Path $script:Out "$Name-sheet.png"), [System.Drawing.Imaging.ImageFormat]::Png)
$sheet.Dispose(); $wfBmp.Dispose()
"wrote $Name-wf.png, $Name-sheet.png in $script:Out"
