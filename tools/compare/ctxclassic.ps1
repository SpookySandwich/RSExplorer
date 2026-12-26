param([switch]$Close, [string]$Name = 'classic', [int]$Sleep = 400)
# Finds the Shell's classic menu (#32768) of this RSExplorer instance, saves it as
# out/<Name>-menu.png, prints its rect and, with -Close, presses Escape on it.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
$wf = Get-RSExplorerProcess
$pid = [WfCmp]::Pid((Get-RSExplorerWindow))
Start-Sleep -Milliseconds $Sleep
$menus = @()
foreach ($w in [WfCmp]::All()) {
  if (-not [WfCmp]::IsWindowVisible($w)) { continue }
  if ([WfCmp]::Cls($w) -ne '#32768') { continue }
  if ([WfCmp]::Pid($w) -ne $pid) { continue }
  $menus += $w
}
if ($menus.Count -eq 0) { 'no classic menu open'; return }
foreach ($m in $menus) {
  $r = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect($m, [ref]$r) | Out-Null
  "classic menu $m at $($r.L),$($r.T) $($r.R - $r.L)x$($r.B - $r.T)"
  $shot = Get-WindowBitmap $m
  $path = Join-Path $script:Out "$Name-menu.png"
  $shot.Bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
  $shot.Bitmap.Dispose()
  "wrote $path"
  if ($Close) {
    foreach ($k in @(0x1B)) {
      [WfCmp]::PostMessage($m, 0x0100, [IntPtr]$k, [IntPtr]1) | Out-Null
      Start-Sleep -Milliseconds 30
      [WfCmp]::PostMessage($m, 0x0101, [IntPtr]$k, [IntPtr]1) | Out-Null
    }
    Start-Sleep -Milliseconds 300
    "after Escape, visible: $([WfCmp]::IsWindowVisible($m))"
  }
}