param(
  [Parameter(Mandatory)][string]$In,
  [ValidateSet('colors', 'scanrow', 'scancol', 'ink', 'near')][string]$Mode = 'scanrow',
  [int]$X = 0, [int]$Y = 0, [int]$W = 0, [int]$H = 0,
  [int]$Row = 0, [int]$Col = 0,
  [int]$MinRun = 4,
  [string]$Bg = '',
  [string]$Color = '',
  [int]$Tol = 2,
  [int]$Max = 40
)
# Reads pixels out of a picture so a comparison can be a number rather than an impression.
# The picture is turned into a plain bitmap first, so the analysis itself needs only System.IO.
#   colors   the colours in the region, most common first
#   scanrow  the runs along one row, long ones only, so text antialiasing does not drown it
#   scancol  the same down one column
#   ink      the bounding box of everything that is not the background colour
#   near     where one row or column is within a tolerance of a colour
Add-Type -AssemblyName System.Drawing.Common
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.IO;

public static class RailProbe {
    static byte[] _bytes;
    static int _w, _h, _stride, _offset;

    public static void Open(string path) {
        _bytes = File.ReadAllBytes(path);
        _offset = BitConverter.ToInt32(_bytes, 10);
        _w = BitConverter.ToInt32(_bytes, 18);
        _h = BitConverter.ToInt32(_bytes, 22);
        _stride = ((_w * 3 + 3) / 4) * 4;
    }

    public static int Width { get { return _w; } }
    public static int Height { get { return _h; } }

    // A bitmap's rows run bottom-up, so row 0 is the picture's last line.
    public static int At(int x, int y) {
        int i = _offset + (_h - 1 - y) * _stride + x * 3;
        return (_bytes[i + 2] << 16) | (_bytes[i + 1] << 8) | _bytes[i];
    }

    static string Runs(int x, int y, int dx, int dy, int count, int minRun) {
        var parts = new List<string>();
        int at = 0;
        int colour = At(x, y);
        for (int i = 1; i <= count; i++) {
            int here = i < count ? At(x + i * dx, y + i * dy) : -1;
            if (here != colour) {
                if (i - at >= minRun) {
                    parts.Add(String.Format("{0}:{1:x6}+{2}", at, colour, i - at));
                }
                at = i;
                colour = here;
            }
        }
        return String.Join(" ", parts);
    }

    public static string ScanRow(int row, int from, int count, int minRun) {
        return Runs(from, row, 1, 0, count, minRun);
    }
    public static string ScanCol(int col, int from, int count, int minRun) {
        return Runs(col, from, 0, 1, count, minRun);
    }

    public static string Colors(int max) {
        var counts = new Dictionary<int, int>();
        for (int y = 0; y < _h; y++) {
            for (int x = 0; x < _w; x++) {
                int p = At(x, y);
                int n;
                counts[p] = counts.TryGetValue(p, out n) ? n + 1 : 1;
            }
        }
        var list = new List<KeyValuePair<int, int>>(counts);
        list.Sort(delegate(KeyValuePair<int, int> a, KeyValuePair<int, int> b) { return b.Value.CompareTo(a.Value); });
        var lines = new List<string>();
        for (int i = 0; i < list.Count && i < max; i++) {
            lines.Add(String.Format("{0:x6} {1}", list[i].Key, list[i].Value));
        }
        return String.Join("\n", lines);
    }

    public static string Ink(int bg) {
        int minX = _w, maxX = -1, minY = _h, maxY = -1;
        for (int y = 0; y < _h; y++) {
            for (int x = 0; x < _w; x++) {
                if (At(x, y) != bg) {
                    if (x < minX) { minX = x; }
                    if (x > maxX) { maxX = x; }
                    if (y < minY) { minY = y; }
                    if (y > maxY) { maxY = y; }
                }
            }
        }
        if (maxX < 0) { return "no ink"; }
        return String.Format("ink x {0}..{1} ({2} wide) y {3}..{4} ({5} tall)", minX, maxX, maxX - minX + 1, minY, maxY, maxY - minY + 1);
    }

    static bool Near(int p, int c, int tol) {
        int dr = Math.Abs(((p >> 16) & 0xff) - ((c >> 16) & 0xff));
        int dg = Math.Abs(((p >> 8) & 0xff) - ((c >> 8) & 0xff));
        int db = Math.Abs((p & 0xff) - (c & 0xff));
        return dr <= tol && dg <= tol && db <= tol;
    }

    // The stretches of one line that are within a tolerance of a colour.
    public static string Near(int x, int y, int dx, int dy, int count, int colour, int tol) {
        var parts = new List<string>();
        int start = -1;
        for (int i = 0; i <= count; i++) {
            bool hit = i < count && Near(At(x + i * dx, y + i * dy), colour, tol);
            if (hit && start < 0) { start = i; }
            if (!hit && start >= 0) { parts.Add(String.Format("{0}..{1} ({2})", start, i - 1, i - start)); start = -1; }
        }
        return parts.Count == 0 ? "none" : String.Join(", ", parts);
    }
}
'@

$src = [System.Drawing.Image]::FromFile((Resolve-Path $In))
if ($W -le 0) { $W = $src.Width - $X }
if ($H -le 0) { $H = $src.Height - $Y }
$tmp = [System.IO.Path]::Combine([System.IO.Path]::GetTempPath(), "railprobe-$PID.bmp")
$crop = New-Object System.Drawing.Bitmap $W, $H, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
$g = [System.Drawing.Graphics]::FromImage($crop)
$g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::Half
$g.DrawImage($src, (New-Object System.Drawing.Rectangle 0, 0, $W, $H), (New-Object System.Drawing.Rectangle $X, $Y, $W, $H), [System.Drawing.GraphicsUnit]::Pixel)
$g.Dispose(); $src.Dispose()
$crop.Save($tmp, [System.Drawing.Imaging.ImageFormat]::Bmp)
$crop.Dispose()
[RailProbe]::Open($tmp)
"region {0}x{1} at {2},{3} of {4}" -f [RailProbe]::Width, [RailProbe]::Height, $X, $Y, (Split-Path $In -Leaf)

switch ($Mode) {
  'colors'  { [RailProbe]::Colors($Max) }
  'scanrow' { [RailProbe]::ScanRow($Row, 0, [RailProbe]::Width, $MinRun) }
  'scancol' { [RailProbe]::ScanCol($Col, 0, [RailProbe]::Height, $MinRun) }
  'ink'     {
    $b = if ($Bg) { [Convert]::ToInt32($Bg, 16) } else { [RailProbe]::At(0, 0) }
    [RailProbe]::Ink($b)
  }
  'near'    {
    $c = [Convert]::ToInt32($Color, 16)
    if ($Col -gt 0) { [RailProbe]::Near($Col, 0, 0, 1, [RailProbe]::Height, $c, $Tol) }
    else { [RailProbe]::Near(0, $Row, 1, 0, [RailProbe]::Width, $c, $Tol) }
  }
}
Remove-Item $tmp -ErrorAction SilentlyContinue
