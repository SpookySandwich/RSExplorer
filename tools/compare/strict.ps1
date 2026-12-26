# Compare unscaled RGB pixels. Reject unequal frames rather than silently scoring an overlap.
param([Parameter(Mandatory)][string]$Explorer,[Parameter(Mandatory)][string]$RSExplorer,[Parameter(Mandatory)][string]$Name)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
if ($Name -notmatch '^[a-z0-9_-]+$') { throw 'Invalid output name' }
$dir=Join-Path $PSScriptRoot "out\$Name"
New-Item -ItemType Directory -Force $dir | Out-Null
$tool=Join-Path $PSScriptRoot 'difftool.exe'
if (!(Test-Path $tool)) { rustc -O "$PSScriptRoot/difftool.rs" -o $tool; if($LASTEXITCODE){throw 'Cannot compile difftool'} }
$ref=[Drawing.Bitmap]::FromFile((Resolve-Path $Explorer).Path)
$actual=[Drawing.Bitmap]::FromFile((Resolve-Path $RSExplorer).Path)
try {
 if($ref.Width -ne $actual.Width -or $ref.Height -ne $actual.Height){throw "Frame dimensions differ. Explorer $($ref.Size), RSExplorer $($actual.Size)"}
 $regions=[ordered]@{full=$ref.Size}
 if($ref.Width -eq 2774 -and $ref.Height -eq 1787){$regions=[ordered]@{full=@(0,0,2774,1787);tabs=@(0,0,2774,80);address=@(0,80,2774,96);commands=@(0,176,2774,96);tree=@(0,272,774,1464);header=@(774,272,1994,58);items=@(774,330,1994,1406);status=@(0,1736,2774,51)}}elseif($ref.Width -eq 1384 -and $ref.Height -eq 892){$regions=[ordered]@{full=@(0,0,1384,892);tabs=@(0,0,1384,40);address=@(0,40,1384,48);commands=@(0,88,1384,48);tree=@(0,136,387,732);header=@(387,136,997,29);items=@(387,165,997,703);status=@(0,868,1384,24)}}else{$regions.full=@(0,0,$ref.Width,$ref.Height)}
 $stats=foreach($key in $regions.Keys){
  $x,$y,$w,$h=$regions[$key]
  foreach($pair in @(@($ref,'ex'),@($actual,'wf'))){
   $bmp=[Drawing.Bitmap]::new($w,$h,[Drawing.Imaging.PixelFormat]::Format24bppRgb)
   # Cut the region out pixel for pixel. The captures carry the display's 192 dpi, and
   # DrawImageUnscaled draws an image at its size in inches — half of it, here — so the region
   # is named in pixels instead. Copy rather than blend: a capture keeps an alpha channel whose
   # zeroes are not transparency but pixels PrintWindow never filled in.
   $g=[Drawing.Graphics]::FromImage($bmp)
   $g.CompositingMode=[Drawing.Drawing2D.CompositingMode]::SourceCopy
   $g.DrawImage($pair[0],(New-Object Drawing.Rectangle 0,0,$w,$h),(New-Object Drawing.Rectangle $x,$y,$w,$h),[Drawing.GraphicsUnit]::Pixel)
   $g.Dispose()
   $bmp.Save("$dir/$($pair[1]).bmp",[Drawing.Imaging.ImageFormat]::Bmp);$bmp.Dispose()
  }
  $result=& $tool strict "$dir/ex.bmp" "$dir/wf.bmp" "$dir/diff.bmp" 0 64
  if($LASTEXITCODE -or $result[0] -notmatch 'strict: (\d+) of (\d+) pixels'){throw 'Strict comparison failed'}
  $img=[Drawing.Image]::FromFile("$dir/diff.bmp");$img.Save("$dir/$key.png",[Drawing.Imaging.ImageFormat]::Png);$img.Dispose()
  [pscustomobject]@{region=$key;different=[int]$Matches[1];total=[int]$Matches[2];percent=[Math]::Round(100*[int]$Matches[1]/[int]$Matches[2],4)}
 }
 $stats | Export-Csv "$dir/counts.csv"
 $stats
} finally {$ref.Dispose();$actual.Dispose()}
