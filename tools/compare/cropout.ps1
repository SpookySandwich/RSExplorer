param([string]$Image, [string]$Out, [int]$X, [int]$Y, [int]$W, [int]$H)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$b = [Drawing.Bitmap]::FromFile($Image)
$w = [Math]::Min($W, $b.Width - $X)
$h = [Math]::Min($H, $b.Height - $Y)
$p = $b.Clone([Drawing.Rectangle]::new($X, $Y, $w, $h), $b.PixelFormat)
$p.Save($Out)
$p.Dispose(); $b.Dispose()
Write-Output ('cropped ' + $w + 'x' + $h)
