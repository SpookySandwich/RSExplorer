param([Parameter(Mandatory)][string]$Name, [string]$Folder = '')
# Captures this instance's RSExplorer client area alone. capture.ps1 wants an Explorer window on the
# test folder as well; a round that works from the reference stills has none, so this is the one
# picture it needs.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not $Folder) { $Folder = $script:DefaultFolder }
$wf = Get-RSExplorerWindow
if ($wf -eq [IntPtr]::Zero) { throw "rsexplorer window missing (run place.ps1)" }
$bmp = Get-ClientBitmap $wf
$png = Join-Path $script:Out "$Name-wf.png"
$bmp.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
$size = "$($bmp.Width) x $($bmp.Height)"
$bmp.Dispose()
"wrote $Name-wf.png in $script:Out ($size)"

