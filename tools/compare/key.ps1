param([Parameter(Mandatory)][ValidateSet('ex', 'wf')][string]$Window, [Parameter(Mandatory)][string[]]$Key, [int]$GapMs = 60, [string]$Folder = '')
# Posts key presses (WM_KEYDOWN / WM_KEYUP) to the window that has keyboard focus in the UI
# thread of Explorer's window or this instance's RSExplorer, without activating anything. For
# Explorer with a menu open that is the menu's XAML input site or the classic menu window.
# Keys: Escape, Enter, Up, Down, Left, Right, Home, End, Tab, Space, Apps, F2, F10, Delete.
# Modifiers are read from the real keyboard by both apps, so chords cannot be posted.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not ('WfKey' -as [type])) {
  Add-Type -TypeDefinition @"
using System; using System.Runtime.InteropServices;
public class WfKey {
  [StructLayout(LayoutKind.Sequential)] public struct GUITHREADINFO { public int cbSize; public int flags; public IntPtr hwndActive, hwndFocus, hwndCapture, hwndMenuOwner, hwndMoveSize, hwndCaret; public int l, t, r, b; }
  [DllImport("user32.dll")] public static extern bool GetGUIThreadInfo(uint tid, ref GUITHREADINFO info);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] public static extern uint MapVirtualKey(uint code, uint type);
}
"@
}
if (-not $Folder) { $Folder = $script:DefaultFolder }
$hwnd = if ($Window -eq 'ex') { Get-ExplorerWindow $Folder } else { Get-RSExplorerWindow }
if ($hwnd -eq [IntPtr]::Zero -and $Window -eq 'ex' -and $env:WF_EXPLORER_HWND) { $hwnd = [IntPtr][int64]$env:WF_EXPLORER_HWND }
if ($hwnd -eq [IntPtr]::Zero) { throw "window $Window not found" }
$codes = @{ Escape = 0x1B; Enter = 0x0D; Up = 0x26; Down = 0x28; Left = 0x25; Right = 0x27; Home = 0x24; End = 0x23; Tab = 0x09; Space = 0x20; Apps = 0x5D; F2 = 0x71; F10 = 0x79; Delete = 0x2E }
$procId = [uint32]0
$tid = [WfKey]::GetWindowThreadProcessId($hwnd, [ref]$procId)
foreach ($name in $Key) {
  if (-not $codes.ContainsKey($name)) { throw "unknown key $name" }
  $info = New-Object WfKey+GUITHREADINFO; $info.cbSize = [System.Runtime.InteropServices.Marshal]::SizeOf($info)
  [WfKey]::GetGUIThreadInfo($tid, [ref]$info) | Out-Null
  $target = if ($info.hwndFocus -ne [IntPtr]::Zero) { $info.hwndFocus } else { $hwnd }
  $vk = [uint32]$codes[$name]
  $scan = [WfKey]::MapVirtualKey($vk, 0)
  $extended = if ($name -in 'Up', 'Down', 'Left', 'Right', 'Home', 'End', 'Apps', 'Delete') { 0x01000000 } else { 0 }
  $down = [IntPtr](1 -bor ($scan -shl 16) -bor $extended)
  $up = [IntPtr]([int64](1 -bor ($scan -shl 16) -bor $extended) -bor 0xC0000000L)
  [WfCmp]::PostMessage($target, 0x0100, [IntPtr]$vk, $down) | Out-Null
  Start-Sleep -Milliseconds 15
  [WfCmp]::PostMessage($target, 0x0101, [IntPtr]$vk, $up) | Out-Null
  "$name to hwnd $target ($([WfCmp]::Cls($target)))"
  Start-Sleep -Milliseconds $GapMs
}
