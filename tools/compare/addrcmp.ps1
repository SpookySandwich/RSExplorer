param(
  [Parameter(Mandatory)][string]$Still,
  [Parameter(Mandatory)][string]$Name,
  [int]$X = 0, [int]$Y = 40, [int]$W = 1387, [int]$H = 60, [int]$Zoom = 3,
  [string]$WfShot = ''
)
# Stacks one region of Explorer's 200% still over this instance's live capture, both at the same
# size in points, enlarged without smoothing: Explorer on top, RSExplorer below.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
Add-Type -AssemblyName System.Drawing
$ex = [System.Drawing.Image]::FromFile((Resolve-Path $Still))
$wfPath = $WfShot
if (-not $wfPath) {
  $hwnd = Get-RSExplorerWindow
  if ($hwnd -eq [IntPtr]::Zero) { throw 'rsexplorer window not found' }
  $bmp = Get-ClientBitmap $hwnd
  $wfPath = Join-Path $script:Out "$Name-wf-src.png"
  $bmp.Save($wfPath, [System.Drawing.Imaging.ImageFormat]::Png); $bmp.Dispose()
}
$wf = [System.Drawing.Image]::FromFile((Resolve-Path $wfPath))
$gap = 6
$dst = New-Object System.Drawing.Bitmap ($W * $Zoom), (($H * $Zoom) * 2 + $gap)
$g = [System.Drawing.Graphics]::FromImage($dst)
$g.Clear([System.Drawing.Color]::FromArgb(255, 0, 160, 255))
$g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::NearestNeighbor
$g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
$g.DrawImage($ex, (New-Object System.Drawing.Rectangle 0, 0, ($W * $Zoom), ($H * $Zoom)), (New-Object System.Drawing.Rectangle ($X * 2), ($Y * 2), ($W * 2), ($H * 2)), [System.Drawing.GraphicsUnit]::Pixel)
$g.DrawImage($wf, (New-Object System.Drawing.Rectangle 0, ($H * $Zoom + $gap), ($W * $Zoom), ($H * $Zoom)), (New-Object System.Drawing.Rectangle $X, $Y, $W, $H), [System.Drawing.GraphicsUnit]::Pixel)
$g.Dispose()
$out = Join-Path $script:Out "$Name-addr.png"
$dst.Save($out, [System.Drawing.Imaging.ImageFormat]::Png); $dst.Dispose(); $ex.Dispose(); $wf.Dispose()
"$out ($W x $H points, zoom $Zoom; explorer on top, rsexplorer below)"

