param([string]$In, [string]$Mode = 'points', [string]$Points = '', [int]$X = 0, [int]$Y = 0, [int]$W = 0, [int]$H = 0, [string]$Step = '1')
# Reads pixels of a picture: '-Mode points -Points "x,y x,y"' gives their colours, '-Mode box' the
# extent of everything that is not the corner colour, '-Mode rows' and '-Mode cols' a profile.
Add-Type -AssemblyName System.Drawing
$bmp = [System.Drawing.Bitmap]::FromFile($In)
$bw = $bmp.Width; $bh = $bmp.Height
$rect = New-Object System.Drawing.Rectangle 0, 0, $bw, $bh
$data = $bmp.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
$stride = $data.Stride
$bytes = New-Object byte[] ($stride * $bh)
[System.Runtime.InteropServices.Marshal]::Copy($data.Scan0, $bytes, 0, $bytes.Length)
$bmp.UnlockBits($data); $bmp.Dispose()
function Hex([int]$x, [int]$y) {
  if ($x -lt 0 -or $y -lt 0 -or $x -ge $bw -or $y -ge $bh) { return '----' }
  $i = $y * $stride + $x * 4
  return ('{0:X2}{1:X2}{2:X2}' -f $bytes[$i + 2], $bytes[$i + 1], $bytes[$i])
}
switch ($Mode) {
  'points' {
    foreach ($pair in ($Points -split '\s+')) {
      $xy = $pair -split ','
      '{0},{1} = #{2}' -f $xy[0], $xy[1], (Hex ([int]$xy[0]) ([int]$xy[1]))
    }
  }
  'rows' {
    for ($y = $Y; $y -lt ($Y + $H); $y++) {
      $line = ''
      for ($x = $X; $x -lt ($X + $W); $x += [int]$Step) { $line += (Hex $x $y) + ' ' }
      '{0}: {1}' -f $y, $line
    }
  }
  'cols' {
    for ($x = $X; $x -lt ($X + $W); $x++) {
      $line = ''
      for ($y = $Y; $y -lt ($Y + $H); $y += [int]$Step) { $line += (Hex $x $y) + ' ' }
      '{0}: {1}' -f $x, $line
    }
  }
}
