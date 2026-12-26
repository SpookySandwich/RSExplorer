param([string]$Left, [string]$Right, [string]$Out, [int]$Pad = 16)
Add-Type -AssemblyName System.Drawing
$a = [System.Drawing.Image]::FromFile($Left)
$b = [System.Drawing.Image]::FromFile($Right)
$w = $a.Width + $b.Width + $Pad * 3
$h = [Math]::Max($a.Height, $b.Height) + $Pad * 2
$sheet = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
$g = [System.Drawing.Graphics]::FromImage($sheet)
$g.Clear([System.Drawing.Color]::FromArgb(20, 20, 20))
$g.DrawImage($a, $Pad, $Pad)
$g.DrawImage($b, $Pad * 2 + $a.Width, $Pad)
$g.Dispose()
$sheet.Save($Out, [System.Drawing.Imaging.ImageFormat]::Png)
"$Out $($w)x$($h)"
