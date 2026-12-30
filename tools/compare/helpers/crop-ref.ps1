param([string]$In,[string]$Out,[int]$X,[int]$Y,[int]$W,[int]$H,[double]$Zoom=1)
Add-Type -AssemblyName System.Drawing
$src = [System.Drawing.Bitmap]::FromFile($In)
$rect = New-Object System.Drawing.Rectangle $X,$Y,$W,$H
$crop = $src.Clone($rect, $src.PixelFormat)
if ($Zoom -ne 1) {
  $w = [int]($W * $Zoom); $h = [int]($H * $Zoom)
  $big = New-Object System.Drawing.Bitmap $w,$h
  $g = [System.Drawing.Graphics]::FromImage($big)
  $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
  $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
  $g.DrawImage($crop, 0, 0, $w, $h)
  $g.Dispose()
  $big.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
  $big.Dispose()
} else {
  $crop.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
}
$crop.Dispose(); $src.Dispose()
Write-Output "ok $Out"
