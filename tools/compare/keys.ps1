param(
  [Parameter(Mandatory)][ValidateSet('ex', 'wf')][string]$Window,
  # One or more keys or chords, sent in order: down, shift+down, ctrl+a, alt+left, f2, enter,
  # or text:abc to type letters.
  [Parameter(Mandatory)][string[]]$Keys,
  [int]$DelayMs = 150,
  # Explorer only: 'list' posts to the file list, 'focus' to whatever child holds the
  # keyboard focus of the window's thread.
  [ValidateSet('list', 'focus')][string]$Target = 'focus',
  [string]$Folder = ''
)
# Sends keys to Explorer or this instance's RSExplorer in the background. Nothing is activated
# and the real keyboard is not touched: the key messages are posted, and a chord's modifiers
# are set in the target thread's own key-state table (which GetKeyState reads) while this
# thread is attached to it, then put back.
. (Join-Path (Split-Path -Parent $MyInvocation.MyCommand.Path) 'common.ps1')
if (-not ('WfKeys' -as [type])) {
  Add-Type -TypeDefinition @'
using System; using System.Text; using System.Threading; using System.Runtime.InteropServices;
public class WfKeys {
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
  [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool attach);
  [DllImport("user32.dll")] static extern bool GetKeyboardState(byte[] s);
  [DllImport("user32.dll")] static extern bool SetKeyboardState(byte[] s);
  [DllImport("user32.dll")] static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint code, uint type);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint thread, ref GUITHREADINFO info);
  [DllImport("user32.dll")] static extern IntPtr FindWindowEx(IntPtr parent, IntPtr after, string cls, string title);
  [DllImport("user32.dll")] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] struct GUITHREADINFO {
    public int cbSize; public int flags; public IntPtr hwndActive, hwndFocus, hwndCapture, hwndMenuOwner, hwndMoveSize, hwndCaret; public RECT rcCaret;
  }
  public static IntPtr Focus(IntPtr top) {
    uint pid; uint thread = GetWindowThreadProcessId(top, out pid);
    var info = new GUITHREADINFO(); info.cbSize = Marshal.SizeOf(typeof(GUITHREADINFO));
    return GetGUIThreadInfo(thread, ref info) ? info.hwndFocus : IntPtr.Zero;
  }
  public static string Cls(IntPtr h) { var sb = new StringBuilder(256); GetClassName(h, sb, 256); return sb.ToString(); }
  // The file list of an Explorer window: the DirectUIHWND inside its SHELLDLL_DefView.
  public static IntPtr FindDeep(IntPtr parent, string cls) {
    IntPtr child = IntPtr.Zero;
    while ((child = FindWindowEx(parent, child, null, null)) != IntPtr.Zero) {
      if (Cls(child) == cls) return child;
      IntPtr deeper = FindDeep(child, cls);
      if (deeper != IntPtr.Zero) return deeper;
    }
    return IntPtr.Zero;
  }
  static bool Extended(uint vk) { return (vk >= 0x21 && vk <= 0x28) || vk == 0x2D || vk == 0x2E; }
  public static void Chord(IntPtr target, uint vk, bool ctrl, bool shift, bool alt, int holdMs) {
    uint pid; uint thread = GetWindowThreadProcessId(target, out pid);
    uint me = GetCurrentThreadId();
    uint scan = MapVirtualKey(vk, 0);
    long down = 1 | ((long)scan << 16) | (Extended(vk) ? 1L << 24 : 0) | (alt ? 1L << 29 : 0);
    long up = down | (1L << 30) | (1L << 31);
    bool mods = ctrl || shift || alt;
    var saved = new byte[256]; var held = new byte[256];
    if (mods) {
      AttachThreadInput(me, thread, true);
      GetKeyboardState(saved); Array.Copy(saved, held, 256);
      if (ctrl) { held[0x11] = 0x80; held[0xA2] = 0x80; }
      if (shift) { held[0x10] = 0x80; held[0xA0] = 0x80; }
      if (alt) { held[0x12] = 0x80; held[0xA4] = 0x80; }
      SetKeyboardState(held);
    }
    PostMessage(target, alt ? 0x0104u : 0x0100u, (IntPtr)vk, (IntPtr)down);
    Thread.Sleep(holdMs);
    PostMessage(target, alt ? 0x0105u : 0x0101u, (IntPtr)vk, (IntPtr)up);
    Thread.Sleep(30);
    if (mods) { SetKeyboardState(saved); AttachThreadInput(me, thread, false); }
  }
  public static void Char(IntPtr target, char letter) { PostMessage(target, 0x0102, (IntPtr)letter, (IntPtr)1); }
}
'@
}
if (-not $Folder) { $Folder = $script:DefaultFolder }
$top = if ($Window -eq 'ex') {
  $found = Get-ExplorerWindow $Folder
  if ($found -eq [IntPtr]::Zero -and $env:WF_EXPLORER_HWND) { [IntPtr][int64]$env:WF_EXPLORER_HWND } else { $found }
} else { Get-RSExplorerWindow }
if ($top -eq [IntPtr]::Zero) { throw "window $Window not found" }
$postTo = $top
if ($Window -eq 'ex') {
  $focus = [WfKeys]::Focus($top)
  $list = [WfKeys]::FindDeep($top, 'DirectUIHWND')
  $view = [WfKeys]::FindDeep($top, 'SHELLDLL_DefView')
  if ($view -ne [IntPtr]::Zero) { $inner = [WfKeys]::FindDeep($view, 'DirectUIHWND'); if ($inner -ne [IntPtr]::Zero) { $list = $inner } }
  $postTo = if ($Target -eq 'focus' -and $focus -ne [IntPtr]::Zero) { $focus } else { $list }
}
$names = @{
  left = 0x25; up = 0x26; right = 0x27; down = 0x28; home = 0x24; end = 0x23; pageup = 0x21; pagedown = 0x22
  enter = 0x0D; escape = 0x1B; esc = 0x1B; tab = 0x09; backspace = 0x08; delete = 0x2E; insert = 0x2D; space = 0x20
  apps = 0x5D
}
1..12 | ForEach-Object { $names["f$_"] = 0x6F + $_ }
$before = [WfKeys]::GetForegroundWindow()
foreach ($key in $Keys) {
  if ($key -like 'text:*') {
    foreach ($letter in $key.Substring(5).ToCharArray()) { [WfKeys]::Char($postTo, $letter); Start-Sleep -Milliseconds 40 }
    Start-Sleep -Milliseconds $DelayMs
    continue
  }
  $parts = $key.ToLower().Split('+')
  $name = $parts[-1]
  $vk = if ($names.ContainsKey($name)) { $names[$name] } elseif ($name.Length -eq 1) { [int][char]$name.ToUpper() } else { throw "unknown key $key" }
  [WfKeys]::Chord($postTo, [uint32]$vk, ($parts -contains 'ctrl'), ($parts -contains 'shift'), ($parts -contains 'alt'), 60)
  Start-Sleep -Milliseconds $DelayMs
}
$after = [WfKeys]::GetForegroundWindow()
"$($Keys -join ' ') to $Window (hwnd $postTo, class $([WfKeys]::Cls($postTo))); foreground unchanged: $($before -eq $after)"
