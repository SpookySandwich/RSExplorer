// Read-only account of one process's memory, by what each region is.
// Without `own` it asks Windows only for page attributes. It never opens the process for reading,
// so it can look at a program somebody is using. With `own`, for processes a test started itself,
// it also reads the first 32 bytes of private allocations to recognise heap segments.
using System; using System.Collections.Generic; using System.IO; using System.Linq; using System.Runtime.InteropServices; using System.Text;
public static class MemoryMap {
 [StructLayout(LayoutKind.Sequential)] struct MBI { public IntPtr Base, Allocation; public uint AllocProtect; public ushort Partition; public IntPtr Size; public uint State, Protect, Type; }
 [StructLayout(LayoutKind.Sequential)] struct WSX { public IntPtr Address; public ulong Flags; }
 [StructLayout(LayoutKind.Sequential)] public struct Counters { public uint cb, faults; public UIntPtr peakWorking, working, a, b, c, d, pagefile, peakCommit, commit, privateWorking; public ulong sharedCommit; }
 [DllImport("kernel32", SetLastError = true)] static extern IntPtr OpenProcess(uint a, bool i, int p);
 [DllImport("kernel32")] static extern bool CloseHandle(IntPtr h);
 [DllImport("kernel32")] static extern IntPtr VirtualQueryEx(IntPtr h, IntPtr a, out MBI m, IntPtr n);
 [DllImport("kernel32")] static extern bool K32QueryWorkingSetEx(IntPtr h, [In, Out] WSX[] w, int n);
 [DllImport("kernel32", CharSet = CharSet.Unicode)] static extern int K32GetMappedFileNameW(IntPtr h, IntPtr a, StringBuilder b, int n);
 [DllImport("kernel32")] static extern bool K32GetProcessMemoryInfo(IntPtr h, out Counters c, uint n);
 [DllImport("kernel32")] static extern bool ReadProcessMemory(IntPtr h, IntPtr a, byte[] b, IntPtr n, out IntPtr r);
 [DllImport("kernel32")] static extern bool GetProcessHandleCount(IntPtr h, out int n);
 [DllImport("user32")] static extern int GetGuiResources(IntPtr h, int kind);
 public class Part { public string Kind, Name; public long Reserved, Committed, Private, Shareable, Shared, Resident; public int Count; }
 public class Report { public Counters Total; public int Handles, Gdi, User; public List<Part> Regions = new List<Part>(); }
 static double M(long b) { return Math.Round(b / 1048576.0, 2); }
 public static Counters Usage(int pid) { var h = OpenProcess(0x1000, false, pid); if (h == IntPtr.Zero) h = OpenProcess(0x400, false, pid); Counters c; K32GetProcessMemoryInfo(h, out c, (uint)Marshal.SizeOf<Counters>()); CloseHandle(h); return c; }
 public static Report Read(int pid, bool own) {
  var h = OpenProcess(own ? 0x410u : 0x400u, false, pid); if (h == IntPtr.Zero) throw new Exception("open " + Marshal.GetLastWin32Error());
  try {
   var r = new Report(); K32GetProcessMemoryInfo(h, out r.Total, (uint)Marshal.SizeOf<Counters>()); GetProcessHandleCount(h, out r.Handles); r.Gdi = GetGuiResources(h, 0); r.User = GetGuiResources(h, 1);
   var all = new List<MBI>(); long at = 0; MBI m;
   while (VirtualQueryEx(h, (IntPtr)at, out m, (IntPtr)Marshal.SizeOf<MBI>()) != IntPtr.Zero) { if (m.State != 0x10000) all.Add(m); long next = (long)m.Base + (long)m.Size; if (next <= at) break; at = next; }
   foreach (var g in all.GroupBy(x => (long)x.Allocation)) {
    var list = g.ToList(); var f = list[0]; var p = new Part { Count = 1 };
    foreach (var x in list) { p.Reserved += (long)x.Size; if (x.State == 0x1000) { p.Committed += (long)x.Size; Pages(h, x, p); } }
    string file = ""; if (f.Type != 0x20000) { var b = new StringBuilder(1024); if (K32GetMappedFileNameW(h, f.Allocation, b, 1024) > 0) file = Path.GetFileName(b.ToString()); }
    if (f.Type == 0x1000000) { p.Kind = "image"; p.Name = file; }
    else if (f.Type == 0x40000) { p.Kind = file == "" ? "section" : "file"; p.Name = file == "" ? "" : (Path.GetExtension(file).ToLowerInvariant()); }
    else {
     bool guard = list.Any(x => (x.Protect & 0x100) != 0), reserve = list[0].State == 0x2000 || (list[0].Protect & 0x100) != 0;
     bool stack = guard && reserve && list[list.Count - 1].State == 0x1000 && list[list.Count - 1].Protect == 4;
     p.Kind = stack ? "stack" : "private"; p.Name = "";
     if (!stack && own && list[0].State == 0x1000) { var b = new byte[32]; IntPtr got; if (ReadProcessMemory(h, f.Allocation, b, (IntPtr)32, out got)) { uint s = BitConverter.ToUInt32(b, 16); if (s == 0xFFEEFFEE) p.Kind = "heap"; else if (s == 0xDDEEDDEE) p.Kind = "segment heap"; } }
     if (p.Kind == "private") p.Name = list.Any(x => x.State == 0x1000 && (x.Protect & 0xF0) != 0) ? "code" : (list[0].Protect & 0x400) != 0 ? "write-combined" : "";
    }
    r.Regions.Add(p);
   }
   return r;
  } finally { CloseHandle(h); }
 }
 static void Pages(IntPtr h, MBI x, Part p) {
  long n = (long)x.Size / 4096; const int Step = 65536;
  for (long i = 0; i < n; i += Step) {
   var w = new WSX[(int)Math.Min(Step, n - i)]; for (int j = 0; j < w.Length; j++) w[j].Address = (IntPtr)((long)x.Base + (i + j) * 4096);
   if (!K32QueryWorkingSetEx(h, w, w.Length * 16)) continue;
   foreach (var e in w) if ((e.Flags & 1) != 0) { p.Resident += 4096; if ((e.Flags >> 15 & 1) != 0) { if ((e.Flags >> 1 & 7) > 1) p.Shared += 4096; else p.Shareable += 4096; } else p.Private += 4096; }
  }
 }
 public static string[] Kinds(Report r) {
  var o = new List<string> { "kind,count,reserved,committed,resident,private,shareable,shared" };
  foreach (var g in r.Regions.GroupBy(p => p.Kind + (p.Name == "code" || p.Name == "write-combined" ? " " + p.Name : "")).OrderByDescending(g => g.Sum(p => p.Private)))
   o.Add(String.Join(",", g.Key, g.Count(), M(g.Sum(p => p.Reserved)), M(g.Sum(p => p.Committed)), M(g.Sum(p => p.Resident)), M(g.Sum(p => p.Private)), M(g.Sum(p => p.Shareable)), M(g.Sum(p => p.Shared))));
  return o.ToArray();
 }
 public static string[] Modules(Report r, int top) { return r.Regions.Where(p => p.Kind == "image").OrderByDescending(p => p.Private).Take(top).Select(p => String.Join(",", p.Name, M(p.Reserved), M(p.Resident), M(p.Private))).ToArray(); }
 public static string[] Biggest(Report r, int top) { return r.Regions.Where(p => p.Kind != "image" && p.Kind != "file").OrderByDescending(p => p.Private).Take(top).Select(p => String.Join(",", p.Kind + " " + p.Name, M(p.Reserved), M(p.Committed), M(p.Private))).ToArray(); }
}
