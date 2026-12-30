param(
  [Parameter(Mandatory)][ValidateSet('ex', 'wf')][string]$Window,
  [Parameter(Mandatory)][int]$X, [Parameter(Mandatory)][int]$Y,
  [ValidateSet('move', 'click', 'right', 'middle', 'double', 'leave')][string]$Kind = 'click',
  [string]$Folder = ''
)
# Sends a background mouse event at a client point (physical pixels) of Explorer or this
# instance's RSExplorer. Nothing is activated and the real pointer does not move.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not $Folder) { $Folder = $script:DefaultFolder }
$hwnd = if ($Window -eq 'ex') { Get-ExplorerWindow $Folder } else { Get-RSExplorerWindow }
if ($hwnd -eq [IntPtr]::Zero) { throw "window $Window not found" }
$target = Send-Mouse $hwnd $X $Y $Kind
"$Kind at $X,$Y on $Window (delivered to hwnd $target, class $([WfCmp]::Cls($target)))"
if (Reset-Input) { "released a mouse capture our test windows were holding" }
