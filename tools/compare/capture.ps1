param([Parameter(Mandatory)][string]$Name, [string]$Folder = '', [int]$Threshold = 0)
# Captures both client areas at full resolution, with Explorer's popups pasted in, and writes
# the red diff: Explorer dimmed, every pixel that differs in red.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not $Folder) { $Folder = $script:DefaultFolder }

$ex = Get-ExplorerWindow $Folder
$wf = Get-RSExplorerWindow
if ($ex -eq [IntPtr]::Zero -or $wf -eq [IntPtr]::Zero) { throw "window missing: explorer=$ex rsexplorer=$wf (run place.ps1)" }
$exBmp = Get-ClientBitmap $ex (Get-ExplorerPopups $ex)
$wfBmp = Get-ClientBitmap $wf
[int]$cw = [Math]::Min($exBmp.Width, $wfBmp.Width); [int]$ch = [Math]::Min($exBmp.Height, $wfBmp.Height)
$paths = @{}
foreach ($pair in @(@('ex', $exBmp), @('wf', $wfBmp))) {
  $png = Join-Path $script:Out "$Name-$($pair[0]).png"
  $bmp = Join-Path $script:Out "$Name-$($pair[0]).bmp"
  # Drawn rather than cloned: Bitmap.Clone into another pixel format comes back black.
  $crop = New-Object System.Drawing.Bitmap $cw, $ch, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
  $cg = [System.Drawing.Graphics]::FromImage($crop)
  $cg.DrawImage($pair[1], (New-Object System.Drawing.Rectangle 0, 0, $cw, $ch), (New-Object System.Drawing.Rectangle 0, 0, $cw, $ch), [System.Drawing.GraphicsUnit]::Pixel)
  $cg.Dispose()
  $crop.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
  $crop.Save($bmp, [System.Drawing.Imaging.ImageFormat]::Bmp)
  $crop.Dispose(); $pair[1].Dispose()
  $paths[$pair[0]] = $bmp
}
$diffBmp = Join-Path $script:Out "$Name-diff.bmp"
& $script:Diff strict $paths['ex'] $paths['wf'] $diffBmp $Threshold 64 | Select-Object -First 1
$d = [System.Drawing.Image]::FromFile($diffBmp)
$d.Save((Join-Path $script:Out "$Name-diff.png"), [System.Drawing.Imaging.ImageFormat]::Png); $d.Dispose()
"wrote $Name-ex.png, $Name-wf.png, $Name-diff.png in $script:Out ($cw x $ch)"
