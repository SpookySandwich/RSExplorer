param([string]$Rows = '90,110', [string]$Name = 'sub')
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
$wfPid = [WfCmp]::Pid((Get-RSExplorerWindow))
function Menus {
  $out = @()
  foreach ($w in [WfCmp]::All()) {
    if (-not [WfCmp]::IsWindowVisible($w)) { continue }
    if ([WfCmp]::Cls($w) -ne '#32768') { continue }
    if ([WfCmp]::Pid($w) -ne $wfPid) { continue }
    $out += $w
  }
  return $out
}
$menus = @(Menus)
if ($menus.Count -eq 0) { 'no classic menu open'; return }
$main = $menus[0]
foreach ($y in ($Rows -split ',' | ForEach-Object { [int]$_ })) {
  $lp = [IntPtr](($y -shl 16) -bor 60)
  [WfCmp]::PostMessage($main, 0x0200, [IntPtr]::Zero, $lp) | Out-Null
  Start-Sleep -Milliseconds 450
  $now = @(Menus)
  "row offset $y -> $($now.Count) menu windows"
  if ($now.Count -gt 1) {
    foreach ($m in $now) {
      $r = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect($m, [ref]$r) | Out-Null
      "  menu $m at $($r.L),$($r.T) $($r.R-$r.L)x$($r.B-$r.T)"
      $shot = Get-WindowBitmap $m
      $shot.Bitmap.Save((Join-Path $script:Out "$Name-$m.png"), [System.Drawing.Imaging.ImageFormat]::Png)
      $shot.Bitmap.Dispose()
    }
    break
  }
}