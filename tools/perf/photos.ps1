# Draw 180 deterministic square images. Saturated panels distinguish actual previews from fallback icons.
param([string]$Root="$PSScriptRoot\..\..\target\wf-photos")
$ErrorActionPreference='Stop'
$dest=[IO.Path]::GetFullPath($Root)
if(Test-Path $dest){throw 'Use a new directory'}
New-Item -ItemType Directory $dest | Out-Null
Add-Type -AssemblyName System.Drawing
$b=[Drawing.Bitmap]::new(512,512)
$g=[Drawing.Graphics]::FromImage($b)
$pen=[Drawing.Pen]::new([Drawing.Color]::White,10)
$font=[Drawing.Font]::new('Segoe UI',90)
try {foreach($i in 1..180){
  $g.Clear([Drawing.Color]::FromArgb(195+($i*7%60),25+($i*11%70),80+($i*5%70)))
  $g.DrawRectangle($pen,18,18,475,475)
  $g.DrawString(('{0:D3}' -f $i),$font,[Drawing.Brushes]::White,138,160)
  $b.Save((Join-Path $dest ('Study-{0:D3}.png' -f $i)),[Drawing.Imaging.ImageFormat]::Png)
}}finally{$pen.Dispose();$font.Dispose();$g.Dispose();$b.Dispose()}
