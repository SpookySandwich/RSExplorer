param([Parameter(Mandatory)][string]$Name, [int]$X, [int]$Y, [int]$W, [int]$H, [int]$Zoom = 2, [string]$Suffix = 'crop')
# Stacks one region of <Name>-ex/-wf/-diff (from capture.ps1) side by side, enlarged without
# smoothing: Explorer on the left, RSExplorer in the middle, the red diff on the right.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
$srcs = @('ex', 'wf', 'diff') | ForEach-Object { Join-Path $script:Out "$Name-$_.png" }
$gap = 8
$o = New-Object System.Drawing.Bitmap (($W * $Zoom + $gap) * 3), ($H * $Zoom)
$g = [System.Drawing.Graphics]::FromImage($o)
$g.Clear([System.Drawing.Color]::FromArgb(255, 0, 160, 255))
$g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
$g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
for ($k = 0; $k -lt 3; $k++) {
  $img = [System.Drawing.Image]::FromFile($srcs[$k])
  $g.DrawImage($img, (New-Object System.Drawing.Rectangle ($k * ($W * $Zoom + $gap)), 0, ($W * $Zoom), ($H * $Zoom)), (New-Object System.Drawing.Rectangle $X, $Y, $W, $H), [System.Drawing.GraphicsUnit]::Pixel)
  $img.Dispose()
}
$g.Dispose()
$path = Join-Path $script:Out "$Name-$Suffix.png"
$o.Save($path, [System.Drawing.Imaging.ImageFormat]::Png); $o.Dispose()
"wrote $path"
