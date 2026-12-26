# Shared helpers, dot-sourced by the other scripts. Everything here works in physical pixels
# and never activates a window.
#
# Two agents can work side by side. Each sets, before running any script:
#   $env:WF_INSTANCE  '' (default) or e.g. '-B'. Picks the installed copy of RSExplorer:
#                     %LOCALAPPDATA%\Programs\RSExplorer<instance>\rsexplorer.exe. Scripts only
#                     find, place, kill and relaunch the RSExplorer running from that path.
#   $env:WF_FOLDER    the test folder (default D:\RSExplorerTest). Explorer's window is found by
#                     its exact title "<leaf> - File Explorer", so give each agent a folder
#                     with a different leaf name.
# The build that -Relaunch installs is <repo>\target\release\rsexplorer.exe, where <repo> is
# two levels above this script, so a git worktree installs its own build.
#
# PowerShell names are not case-sensitive: never name a handle $h next to a height $H.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
if (-not ('WfCmp' -as [type])) {
  Add-Type -TypeDefinition @'
using System; using System.Collections.Generic; using System.Text; using System.Runtime.InteropServices;
public class WfCmp {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern bool SetProcessDpiAwarenessContext(IntPtr v);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern bool ScreenToClient(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr GetAncestor(IntPtr h, uint flags);
  [DllImport("user32.dll")] public static extern IntPtr RealChildWindowFromPoint(IntPtr h, POINT p);
  [DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern IntPtr GetCapture();
  [DllImport("user32.dll")] public static extern bool ReleaseCapture();
  public struct RECT { public int L, T, R, B; }
  public struct POINT { public int X, Y; }
  public static List<IntPtr> All() { var f = new List<IntPtr>(); EnumWindows(delegate(IntPtr h, IntPtr l) { f.Add(h); return true; }, IntPtr.Zero); return f; }
  public static string Title(IntPtr h) { var sb = new StringBuilder(512); GetWindowText(h, sb, 512); return sb.ToString(); }
  public static string Cls(IntPtr h) { var sb = new StringBuilder(256); GetClassName(h, sb, 256); return sb.ToString(); }
  public static uint Pid(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return p; }
}
'@
}
# Per-monitor aware, so every coordinate is a physical pixel at 200%.
[WfCmp]::SetProcessDpiAwarenessContext([IntPtr](-4)) | Out-Null

$script:Here = $PSScriptRoot
$script:Repo = (Resolve-Path (Join-Path $script:Here '..\..')).Path
# What git ignores is only in the main checkout, which a worktree finds through git.
$common = git -C $script:Here rev-parse --path-format=absolute --git-common-dir
$script:Main = if ($common) { Split-Path $common } else { $script:Repo }
$script:Out = Join-Path $script:Here 'out'
New-Item -ItemType Directory -Force $script:Out | Out-Null
$script:Diff = Join-Path $script:Here 'difftool.exe'
# The compiled diff is not in git; a worktree uses the main checkout's copy.
if (-not (Test-Path $script:Diff)) { $script:Diff = Join-Path $script:Main 'tools\compare\difftool.exe' }
# Windows are 1400x900 points at whatever scaling the display has now (the user changes it
# between 100% and 200%), so every capture is the same layout in points.
if (-not ('WfDpi' -as [type])) {
  Add-Type -TypeDefinition 'using System.Runtime.InteropServices; public class WfDpi { [DllImport("user32.dll")] public static extern uint GetDpiForSystem(); }'
}
$script:Scale = [WfDpi]::GetDpiForSystem() / 96.0
$script:Width = [int](1400 * $script:Scale)
$script:Height = [int](900 * $script:Scale)
$script:Instance = if ($env:WF_INSTANCE) { $env:WF_INSTANCE } else { '' }
$script:Exe = Join-Path $env:LOCALAPPDATA "Programs\RSExplorer$($script:Instance)\rsexplorer.exe"
$script:DefaultFolder = if ($env:WF_FOLDER) { $env:WF_FOLDER } else { 'D:\RSExplorerTest' }
$script:ExplorerPids = @(Get-Process explorer -ErrorAction SilentlyContinue | ForEach-Object { [uint32]$_.Id })

function Get-ExplorerWindow([string]$Folder = $script:DefaultFolder) {
  $title = (Split-Path $Folder -Leaf) + ' - File Explorer'
  foreach ($w in [WfCmp]::All()) {
    if ([WfCmp]::Cls($w) -eq 'CabinetWClass' -and [WfCmp]::IsWindowVisible($w) -and [WfCmp]::Title($w) -eq $title) { return $w }
  }
  # A search, a navigation or a special page (This PC, Home, Recycle Bin) renames the
  # window or drops the folder from its title, so fall back to the handle place.ps1
  # printed: an agent sets WF_EXPLORER_HWND to the window it keeps open.
  if ($env:WF_EXPLORER_HWND) { return [IntPtr][int64]$env:WF_EXPLORER_HWND }
  return [IntPtr]::Zero
}

function Get-RSExplorerProcess {
  Get-Process rsexplorer -ErrorAction SilentlyContinue | Where-Object {
    try { $_.Path -eq $script:Exe } catch { $false }
  }
}

function Get-RSExplorerWindow {
  $p = Get-RSExplorerProcess | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
  if ($p) { return [IntPtr]$p.MainWindowHandle }
  return [IntPtr]::Zero
}

# Explorer's XAML popups (menus, tooltips). RSExplorer has none: its menus are in its window.
# A popup is kept when it belongs to the given Explorer window, so two agents' Explorer
# windows do not show each other's menus; a popup whose owner cannot be read is kept too.
function Get-ExplorerPopups([IntPtr]$Owner = [IntPtr]::Zero) {
  $found = @()
  foreach ($w in [WfCmp]::All()) {
    if (-not [WfCmp]::IsWindowVisible($w) -or [WfCmp]::Title($w) -ne 'PopupHost') { continue }
    if ($script:ExplorerPids -notcontains [WfCmp]::Pid($w)) { continue }
    if ($Owner -ne [IntPtr]::Zero) {
      $root = [WfCmp]::GetAncestor($w, 3)  # GA_ROOTOWNER
      if ($root -ne [IntPtr]::Zero -and $root -ne $w -and $root -ne $Owner) { continue }
    }
    $found += $w
  }
  return $found
}

function Get-ClientOrigin([IntPtr]$hwnd) {
  $p = New-Object WfCmp+POINT; [WfCmp]::ClientToScreen($hwnd, [ref]$p) | Out-Null
  $c = New-Object WfCmp+RECT; [WfCmp]::GetClientRect($hwnd, [ref]$c) | Out-Null
  return @{ X = $p.X; Y = $p.Y; W = $c.R; H = $c.B }
}

# PrintWindow with PW_RENDERFULLCONTENT: works while the window is covered. 32bppRgb: PrintWindow
# leaves alpha at 0, which an ARGB bitmap would treat as transparent.
function Get-WindowBitmap([IntPtr]$hwnd) {
  $r = New-Object WfCmp+RECT; [WfCmp]::GetWindowRect($hwnd, [ref]$r) | Out-Null
  $bmp = New-Object System.Drawing.Bitmap ([int]($r.R - $r.L)), ([int]($r.B - $r.T)), ([System.Drawing.Imaging.PixelFormat]::Format32bppRgb)
  $g = [System.Drawing.Graphics]::FromImage($bmp)
  $hdc = $g.GetHdc(); [WfCmp]::PrintWindow($hwnd, $hdc, 2) | Out-Null; $g.ReleaseHdc($hdc); $g.Dispose()
  return @{ Bitmap = $bmp; X = $r.L; Y = $r.T }
}

# The client area of a window as a 24-bit bitmap, with popups pasted at their screen position.
# Popups capture their transparent margin as pure black, which is keyed out.
function Get-ClientBitmap([IntPtr]$hwnd, [IntPtr[]]$Popups = @()) {
  $win = Get-WindowBitmap $hwnd
  $o = Get-ClientOrigin $hwnd
  $client = New-Object System.Drawing.Bitmap $o.W, $o.H, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
  $g = [System.Drawing.Graphics]::FromImage($client)
  $src = New-Object System.Drawing.Rectangle ($o.X - $win.X), ($o.Y - $win.Y), $o.W, $o.H
  $g.DrawImage($win.Bitmap, (New-Object System.Drawing.Rectangle 0, 0, $o.W, $o.H), $src, [System.Drawing.GraphicsUnit]::Pixel)
  $win.Bitmap.Dispose()
  foreach ($p in $Popups) {
    $pop = Get-WindowBitmap $p
    $keys = New-Object System.Drawing.Imaging.ImageAttributes
    $keys.SetColorKey([System.Drawing.Color]::FromArgb(0, 0, 0), [System.Drawing.Color]::FromArgb(0, 0, 0))
    $dst = New-Object System.Drawing.Rectangle ($pop.X - $o.X), ($pop.Y - $o.Y), $pop.Bitmap.Width, $pop.Bitmap.Height
    $g.DrawImage($pop.Bitmap, $dst, 0, 0, $pop.Bitmap.Width, $pop.Bitmap.Height, [System.Drawing.GraphicsUnit]::Pixel, $keys)
    $pop.Bitmap.Dispose()
  }
  $g.Dispose()
  return $client
}

# Test windows live off every monitor and at the bottom of the z-order, so they never cover the
# user's screen. PrintWindow, posted messages and UI Automation all work there.
#
# With several monitors the virtual desktop is wider than any one of them, and a window at a
# negative x still lands on the left-hand screen: park below the whole desktop instead.
if (-not ('WfScreen' -as [type])) {
  Add-Type -TypeDefinition @'
using System; using System.Runtime.InteropServices;
public class WfScreen {
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
  public static int Top() { return GetSystemMetrics(77); }
  public static int Left() { return GetSystemMetrics(76); }
  public static int Width() { return GetSystemMetrics(78); }
  public static int Height() { return GetSystemMetrics(79); }
}
'@
}
$script:ParkX = [WfScreen]::Left() + 40
$script:ParkY = [WfScreen]::Top() + [WfScreen]::Height() + 200

# Posts the remaining button releases to whichever of our windows is still holding the mouse
# capture, and says whether it had to. A press sent without its release leaves the renderer with
# the capture, and from then on every click on the machine lands in that window instead of the
# user's own work — the worst thing a background test can do. Every script that presses must end
# with this, and never leave a press open.
function Reset-Input {
  $held = [WfCmp]::GetCapture()
  if ($held -eq [IntPtr]::Zero) { return $false }
  $class = [WfCmp]::Cls($held)
  $title = [WfCmp]::Title($held)
  # Only our own test windows: never touch the user's application.
  $ours = $class -eq 'GpuiFast::Window' -or $title -eq 'RSExplorer' -or $title -like 'RSExplorer*' -or $class -eq 'CabinetWClass'
  if (-not $ours) { return $false }
  [WfCmp]::PostMessage($held, 0x0202, [IntPtr]0, [IntPtr]0) | Out-Null   # WM_LBUTTONUP
  [WfCmp]::PostMessage($held, 0x0205, [IntPtr]0, [IntPtr]0) | Out-Null   # WM_RBUTTONUP
  [WfCmp]::PostMessage($held, 0x0209, [IntPtr]0, [IntPtr]0) | Out-Null   # WM_MBUTTONUP
  [WfCmp]::PostMessage($held, 0x001F, [IntPtr]0, [IntPtr]0) | Out-Null   # WM_CANCELMODE
  Start-Sleep -Milliseconds 120
  [WfCmp]::ReleaseCapture() | Out-Null
  return $true
}

function Set-WindowPlace([IntPtr]$hwnd) {  if ([WfCmp]::IsIconic($hwnd)) { [WfCmp]::ShowWindow($hwnd, 4) | Out-Null; Start-Sleep -Milliseconds 400 }
  for ($i = 0; $i -lt 3; $i++) {
    # HWND_BOTTOM, SWP_NOACTIVATE
    [WfCmp]::SetWindowPos($hwnd, [IntPtr]1, $script:ParkX, $script:ParkY, $script:Width, $script:Height, 0x10) | Out-Null
    Start-Sleep -Milliseconds 350
  }
}

# Posts mouse messages to whichever child window sits under a client point of a top-level
# window, without moving the real pointer or activating anything. Explorer's XAML content
# lives in a child window; RSExplorer takes input on its top-level window.
function Send-Mouse([IntPtr]$hwnd, [int]$X, [int]$Y, [ValidateSet('move', 'click', 'right', 'middle', 'double', 'leave')][string]$Kind = 'click') {
  $o = Get-ClientOrigin $hwnd
  $screen = New-Object WfCmp+POINT; $screen.X = $o.X + $X; $screen.Y = $o.Y + $Y
  $target = $hwnd
  for ($depth = 0; $depth -lt 8; $depth++) {
    $local = New-Object WfCmp+POINT; $local.X = $screen.X; $local.Y = $screen.Y
    [WfCmp]::ScreenToClient($target, [ref]$local) | Out-Null
    $child = [WfCmp]::RealChildWindowFromPoint($target, $local)
    if ($child -eq [IntPtr]::Zero -or $child -eq $target) { break }
    $target = $child
  }
  $pt = New-Object WfCmp+POINT; $pt.X = $screen.X; $pt.Y = $screen.Y
  [WfCmp]::ScreenToClient($target, [ref]$pt) | Out-Null
  $lp = [IntPtr]((($pt.Y -band 0xFFFF) -shl 16) -bor ($pt.X -band 0xFFFF))
  $post = { param($m, $w) [WfCmp]::PostMessage($target, $m, [IntPtr]$w, $lp) | Out-Null }
  switch ($Kind) {
    'move' { & $post 0x0200 0 }
    'leave' { [WfCmp]::PostMessage($target, 0x02A3, [IntPtr]0, [IntPtr]0) | Out-Null }
    'click' { & $post 0x0200 0; Start-Sleep -Milliseconds 20; & $post 0x0201 1; Start-Sleep -Milliseconds 40; & $post 0x0202 0 }
    'right' { & $post 0x0200 0; Start-Sleep -Milliseconds 20; & $post 0x0204 2; Start-Sleep -Milliseconds 40; & $post 0x0205 0 }
    'middle' { & $post 0x0200 0; Start-Sleep -Milliseconds 20; & $post 0x0207 16; Start-Sleep -Milliseconds 40; & $post 0x0208 0 }
    'double' { & $post 0x0200 0; & $post 0x0201 1; & $post 0x0202 0; Start-Sleep -Milliseconds 60; & $post 0x0203 1; & $post 0x0202 0 }
  }
  return $target
}
