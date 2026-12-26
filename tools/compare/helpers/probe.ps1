param([string]$In,[int]$X=0,[int]$Y=0,[int]$W=0,[int]$H=0,[string]$Mode='box',[int]$R=0,[int]$G=0,[int]$B=0,[int]$Tol=0)
Add-Type -AssemblyName System.Drawing
$bmp = [System.Drawing.Bitmap]::FromFile($In)
$rw = $bmp.Width; $rh = $bmp.Height
$rect = New-Object System.Drawing.Rectangle 0,0,$rw,$rh
$data = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$stride = $data.Stride
$bytes = New-Object byte[] ($stride * $rh)
[System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
$bmp.UnlockBits($data)
if ($W -le 0) { $W = $rw - $X }
if ($H -le 0) { $H = $rh - $Y }
function Pix([int]$x, [int]$y) {
  $i = $y * $stride + $x * 4
  return ($bytes[$i + 2] -shl 16) -bor ($bytes[$i + 1] -shl 8) -bor $bytes[$i]
}
$bgc = Pix $X $Y
switch ($Mode) {
  'box' {
    $minx = 999999; $miny = 999999; $maxx = -1; $maxy = -1
    for ($y = $Y; $y -lt ($Y + $H); $y++) {
      for ($x = $X; $x -lt ($X + $W); $x++) {
        if ((Pix $x $y) -ne $bgc) {
          if ($x -lt $minx) { $minx = $x }; if ($x -gt $maxx) { $maxx = $x }
          if ($y -lt $miny) { $miny = $y }; if ($y -gt $maxy) { $maxy = $y }
        }
      }
    }
    'bg #{0:X6}; diff box {1},{2} {3}x{4}' -f $bgc, $minx, $miny, ($maxx - $minx + 1), ($maxy - $miny + 1)
  }
  'rows' {
    for ($y = $Y; $y -lt ($Y + $H); $y++) {
      $n = 0
      for ($x = $X; $x -lt ($X + $W); $x++) { if ((Pix $x $y) -ne $bgc) { $n++ } }
      '{0}: {1}' -f $y, $n
    }
  }
  'cols' {
    for ($x = $X; $x -lt ($X + $W); $x++) {
      $n = 0
      for ($y = $Y; $y -lt ($Y + $H); $y++) { if ((Pix $x $y) -ne $bgc) { $n++ } }
      '{0}: {1}' -f $x, $n
    }
  }
  'at' {
    for ($y = $Y; $y -lt ($Y + $H); $y++) {
      $line = ''
      for ($x = $X; $x -lt ($X + $W); $x++) { $line += ('{0:X6} ' -f (Pix $x $y)) }
      '{0}: {1}' -f $y, $line
    }
  }
  'count' {
    $n = 0
    for ($y = $Y; $y -lt ($Y + $H); $y++) { for ($x = $X; $x -lt ($X + $W); $x++) { if ((Pix $x $y) -eq (($R -shl 16) -bor ($G -shl 8) -bor $B)) { $n++ } } }
    'count of #{0:X2}{1:X2}{2:X2} = {3}' -f $R, $G, $B, $n
  }
}
$bmp.Dispose()
