param(
  [Parameter(Mandatory)][string]$Path,
  [Parameter(Mandatory)][ValidateSet('row','col','ink','blobs')][string]$Mode,
  [int]$X = 0, [int]$Y = 0, [int]$W = 0, [int]$H = 0,
  [int]$X0 = 0, [int]$X1 = 0, [int]$Y0 = 0, [int]$Y1 = 0,
  [int]$Tolerance = 6, [int]$Gap = 2
)
# Reads pixels. Mode row/col: the runs of one colour along a line. Mode ink: the bounds of
# everything that differs from the colour at -X -Y. Mode blobs: the horizontal runs of ink in
# the -X -Y -W -H box, each with its own bounds, so a trail's glyphs, chevrons and labels can be
# told apart. Runs separated by at most -Gap blank columns are one run.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$srcImage = [System.Drawing.Image]::FromFile((Resolve-Path $Path).Path)
$bit = New-Object System.Drawing.Bitmap $srcImage
$srcImage.Dispose()
function Hex($c) { '{0:X2}{1:X2}{2:X2}' -f $c.R, $c.G, $c.B }
function Same($a, $b, $t) { return ([Math]::Abs($a.R-$b.R) -le $t) -and ([Math]::Abs($a.G-$b.G) -le $t) -and ([Math]::Abs($a.B-$b.B) -le $t) }
if ($Mode -eq 'row' -or $Mode -eq 'col') {
  $isRow = $Mode -eq 'row'
  if ($isRow) { if (-not $X1) { $X1 = $bit.Width - 1 }; $from = $X0; $to = $X1; $line = $Y }
  else { if (-not $Y1) { $Y1 = $bit.Height - 1 }; $from = $Y0; $to = $Y1; $line = $X }
  $prevC = $null; $startAt = $from
  for ($i = $from; $i -le $to; $i++) {
    $c = if ($isRow) { $bit.GetPixel($i, $line) } else { $bit.GetPixel($line, $i) }
    if ($null -eq $prevC) { $prevC = $c; $startAt = $i; continue }
    if (-not (Same $c $prevC $Tolerance)) {
      '{0,5}..{1,-5} {2}' -f $startAt, ($i - 1), (Hex $prevC)
      $prevC = $c; $startAt = $i
    }
  }
  '{0,5}..{1,-5} {2}' -f $startAt, $to, (Hex $prevC)
  $bit.Dispose(); return
}
if (-not $W) { $W = $bit.Width - $X }; if (-not $H) { $H = $bit.Height - $Y }
$bgC = $bit.GetPixel($X, $Y)
$topY = New-Object int[] $W; $botY = New-Object int[] $W; $count = New-Object int[] $W
for ($k = 0; $k -lt $W; $k++) { $topY[$k] = -1; $botY[$k] = -1 }
for ($k = 0; $k -lt $W; $k++) {
  for ($j = $Y; $j -lt ($Y + $H); $j++) {
    $c = $bit.GetPixel(($X + $k), $j)
    if (-not (Same $c $bgC $Tolerance)) {
      $count[$k]++
      if ($topY[$k] -lt 0) { $topY[$k] = $j }
      $botY[$k] = $j
    }
  }
}
$minX = 1e9; $minY = 1e9; $maxX = -1; $maxY = -1
for ($k = 0; $k -lt $W; $k++) {
  if ($count[$k] -gt 0) {
    if (($X + $k) -lt $minX) { $minX = $X + $k }; if (($X + $k) -gt $maxX) { $maxX = $X + $k }
    if ($topY[$k] -lt $minY) { $minY = $topY[$k] }; if ($botY[$k] -gt $maxY) { $maxY = $botY[$k] }
  }
}
if ($maxX -lt 0) { "no ink (background $((Hex $bgC)))"; $bit.Dispose(); return }
"ink: x $minX..$maxX ($($maxX - $minX + 1) wide), y $minY..$maxY ($($maxY - $minY + 1) tall), background $((Hex $bgC))"
if ($Mode -eq 'ink') { $bit.Dispose(); return }
$runStart = -1; $lastInk = -2
for ($k = 0; $k -le $W; $k++) {
  $inked = ($k -lt $W) -and ($count[$k] -gt 0)
  if ($inked) { if ($runStart -lt 0) { $runStart = $k }; $lastInk = $k; continue }
  if ($runStart -ge 0 -and ($k - $lastInk) -gt $Gap) {
    $t = 99999; $b = -1
    for ($m = $runStart; $m -le $lastInk; $m++) { if ($topY[$m] -ge 0 -and $topY[$m] -lt $t) { $t = $topY[$m] }; if ($botY[$m] -gt $b) { $b = $botY[$m] } }
    '{0,5}..{1,-5} w {2,-4} y {3}..{4} (h {5})' -f ($X + $runStart), ($X + $lastInk), ($lastInk - $runStart + 1), $t, $b, ($b - $t + 1)
    $runStart = -1; $lastInk = -2
  }
}
$bit.Dispose()

