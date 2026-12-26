param([string]$PathA, [string]$PathB, [int]$X0 = 0, [int]$Y0 = 0, [int]$X1 = 0, [int]$Y1 = 0)
# Boxes of what changed between two captures of the same window, so a drag picture and the tip
# under it can be measured where the pointer holds them.
Add-Type -AssemblyName System.Drawing
$first = [System.Drawing.Bitmap]::FromFile($PathA)
$second = [System.Drawing.Bitmap]::FromFile($PathB)
if ($X1 -eq 0) { $X1 = [Math]::Min($first.Width, $second.Width) }
if ($Y1 -eq 0) { $Y1 = [Math]::Min($first.Height, $second.Height) }
$minX = 999999; $minY = 999999; $maxX = -1; $maxY = -1; $n = 0
for ($y = $Y0; $y -lt $Y1; $y++) {
  for ($x = $X0; $x -lt $X1; $x++) {
    $pa = $first.GetPixel($x, $y); $pb = $second.GetPixel($x, $y)
    if ([Math]::Abs($pa.R - $pb.R) + [Math]::Abs($pa.G - $pb.G) + [Math]::Abs($pa.B - $pb.B) -gt 24) {
      $n++
      if ($x -lt $minX) { $minX = $x }; if ($x -gt $maxX) { $maxX = $x }
      if ($y -lt $minY) { $minY = $y }; if ($y -gt $maxY) { $maxY = $y }
    }
  }
}
"changed pixels: $n; box x $minX..$maxX y $minY..$maxY"
$first.Dispose(); $second.Dispose()
