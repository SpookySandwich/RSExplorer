# Start RSExplorer on a fresh, non-input desktop. Never switch desktops.
# Only the worker thread can see the test window. No fallback to the interactive desktop.
param(
 [string]$Name='audit', [string]$Folder='D:\RSExplorerTest',
 [ValidateSet('Folder','Select','Shell','Home','Computer','Gallery','Bin','WinE','Session')] [string]$Launch='Folder',
 [int]$Width=1400, [int]$Height=900, [string]$Steps='still',
 [string]$Binary='target\release\rsexplorer.exe'
)
$ErrorActionPreference='Stop'
if ($Name -notmatch '^[a-z0-9_-]+$') { throw 'Invalid capture name' }
$root=Join-Path $PSScriptRoot "out\$Name"
New-Item -ItemType Directory -Force $root | Out-Null
$exe=(Resolve-Path -LiteralPath $Binary).ProviderPath
$fixture=if ($Launch -in 'Home','Computer','Gallery','Bin','WinE','Session') { '' } else { (Resolve-Path -LiteralPath $Folder).ProviderPath }
if ($fixture -and ![IO.Path]::IsPathFullyQualified($fixture)) { throw 'Expected an absolute fixture path' }
if ($fixture.Contains('"')) { throw 'Invalid path' }
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies @('System.Drawing.Common','System.Drawing.Primitives','System.Runtime.InteropServices','System.ComponentModel.Primitives','Microsoft.Win32.Primitives','System.Threading.Thread','System.Diagnostics.Process','System.Diagnostics.TraceSource','System.Threading','System.Collections','System.Collections.NonGeneric','System.ComponentModel.TypeConverter','System.Private.Windows.Core','System.Private.Windows.GdiPlus') -TypeDefinition @'
using System;
using System.Text;
using System.IO;
using System.Threading;
using System.Drawing;
using System.Drawing.Imaging;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.InteropServices;
using System.ComponentModel;
public static class IsolatedRSExplorer {
 [StructLayout(LayoutKind.Sequential,CharSet=CharSet.Unicode)] struct Startup {public int cb; public string reserved,desktop,title; public int x,y,w,h,cx,cy,fill,flags; public short show,n; public IntPtr bytes,input,output,error;}
 [StructLayout(LayoutKind.Sequential)] struct Info {public IntPtr process,thread; public int pid,tid;}
 [StructLayout(LayoutKind.Sequential)] struct Rect {public int l,t,r,b;}
 [StructLayout(LayoutKind.Sequential)] struct Pt {public int x,y;}
 [StructLayout(LayoutKind.Sequential)] struct Counters {
  public uint size,faults;
  public UIntPtr peak,working,pagedPeak,paged,nonPagedPeak,nonPaged,pagefile,pagefilePeak,commit,privateWorking;
  public ulong sharedCommit;
 }
 [DllImport("kernel32")] static extern bool K32GetProcessMemoryInfo(IntPtr h,out Counters counters,uint bytes);
 delegate bool Each(IntPtr h,IntPtr data);
 [DllImport("user32",CharSet=CharSet.Unicode,SetLastError=true)] static extern IntPtr CreateDesktop(string name,IntPtr d,IntPtr m,int f,int access,IntPtr s);
 [DllImport("user32")] static extern bool CloseDesktop(IntPtr d);
 [StructLayout(LayoutKind.Sequential)] struct SecurityAttributes {public int length; public IntPtr descriptor; public int inherit;}
 [DllImport("advapi32",CharSet=CharSet.Unicode,SetLastError=true)]
 static extern bool ConvertStringSecurityDescriptorToSecurityDescriptor(string text,int revision,out IntPtr descriptor,IntPtr size);
 [DllImport("kernel32")] static extern IntPtr LocalFree(IntPtr memory);
 // Windows runs preview handlers at low integrity and lets them draw on the
 // user's own desktop. A new desktop keeps them out unless it is labelled the
 // same way. The label is given as the desktop is made, so it can never reach
 // another one. Everything else about its security stays the default.
 static IntPtr PrivateDesktop(string name){
  if(!ConvertStringSecurityDescriptorToSecurityDescriptor("S:(ML;;NW;;;LW)",1,out IntPtr descriptor,IntPtr.Zero))
   throw new Exception("Win32 error "+Marshal.GetLastWin32Error());
  IntPtr memory=Marshal.AllocHGlobal(Marshal.SizeOf<SecurityAttributes>());
  try{
   Marshal.StructureToPtr(new SecurityAttributes{length=Marshal.SizeOf<SecurityAttributes>(),descriptor=descriptor},memory,false);
   var desk=CreateDesktop(name,IntPtr.Zero,IntPtr.Zero,0,0x1ff,memory);
   if(desk==IntPtr.Zero)throw new Exception("Win32 error "+Marshal.GetLastWin32Error());
   return desk;
  }finally{Marshal.FreeHGlobal(memory);LocalFree(descriptor);}
 }
 [DllImport("user32",SetLastError=true)] static extern bool SetThreadDesktop(IntPtr d);
 [DllImport("user32")] static extern bool EnumDesktopWindows(IntPtr d,Each cb,IntPtr data);
 [DllImport("user32")] static extern int GetWindowThreadProcessId(IntPtr h,out int pid);
 [DllImport("user32",EntryPoint="GetWindow")] static extern IntPtr WindowOwner(IntPtr h,uint which);
 [DllImport("user32",EntryPoint="GetWindowLongW")] static extern uint PopupStyle(IntPtr h,int index);
 [DllImport("user32")] static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32")] static extern bool IsWindowEnabled(IntPtr h);
 [DllImport("user32")] static extern bool GetClientRect(IntPtr h,out Rect r);
 [DllImport("user32")] static extern bool GetWindowRect(IntPtr h,out Rect r);
 [DllImport("user32")] static extern bool ClientToScreen(IntPtr h,ref Pt point);
 [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h,StringBuilder text,int size);
 [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h,StringBuilder text,int size);
 [DllImport("user32")] static extern bool IsZoomed(IntPtr h);
 [DllImport("user32",EntryPoint="SendMessageTimeoutW",SetLastError=true)]
 static extern IntPtr WindowCommand(IntPtr h,uint msg,IntPtr w,IntPtr l,uint flags,uint timeout,out IntPtr result);
 [DllImport("user32",EntryPoint="SendMessageTimeoutW",SetLastError=true)]
 static extern IntPtr DpiMessage(IntPtr h,uint msg,IntPtr w,ref Rect l,uint flags,uint timeout,out IntPtr result);
 [DllImport("user32")] static extern bool SetWindowPos(IntPtr h,IntPtr z,int x,int y,int w,int ht,int f);
 [DllImport("user32")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr v);
 [DllImport("user32")] static extern uint GetDpiForWindow(IntPtr h);
 [DllImport("user32")] static extern bool PrintWindow(IntPtr h,IntPtr dc,int f);
 [DllImport("user32")] static extern bool PostMessage(IntPtr h,int msg,IntPtr a,IntPtr b);
 [DllImport("kernel32",CharSet=CharSet.Unicode,SetLastError=true)] static extern bool CreateProcess(string exe,StringBuilder args,IntPtr a,IntPtr b,bool inherit,int flags,IntPtr env,string cwd,ref Startup si,out Info pi);
 [DllImport("kernel32")] static extern bool CloseHandle(IntPtr h);
 [DllImport("kernel32")] static extern bool TerminateProcess(IntPtr h,int code);
 [DllImport("kernel32")] static extern uint WaitForSingleObject(IntPtr h,int ms);

 // A Shell extension may start a helper of its own. Keep the entire test
 // process tree on one lifetime, including processes spawned during launch.
 [StructLayout(LayoutKind.Sequential)] struct BasicLimits {
  public long processTime,jobTime;
  public uint flags;
  public UIntPtr minWorking,maxWorking;
  public uint count;
  public UIntPtr affinity;
  public uint priority,scheduling;
 }
 [StructLayout(LayoutKind.Sequential)] struct ExtendedLimits {
  public BasicLimits basic;
  public ulong reads,writes,other,readBytes,writeBytes,otherBytes;
  public UIntPtr processMemory,jobMemory,peakProcess,peakJob;
 }
 [StructLayout(LayoutKind.Sequential)] struct Accounting {
  public long user,kernel,periodUser,periodKernel;
  public uint faults,total,active,terminated;
 }
 [DllImport("kernel32",CharSet=CharSet.Unicode,SetLastError=true)]
 static extern IntPtr CreateJobObject(IntPtr security,string name);
 [DllImport("kernel32",SetLastError=true)]
 static extern bool SetInformationJobObject(IntPtr job,int kind,ref ExtendedLimits limits,int length);
 [DllImport("kernel32",SetLastError=true)]
 static extern bool QueryInformationJobObject(IntPtr job,int kind,out Accounting accounting,int length,IntPtr returned);
 [DllImport("kernel32",SetLastError=true)] static extern bool AssignProcessToJobObject(IntPtr job,IntPtr process);
 [DllImport("kernel32",SetLastError=true)] static extern bool TerminateJobObject(IntPtr job,uint code);
 [DllImport("kernel32",SetLastError=true)] static extern uint ResumeThread(IntPtr thread);
 sealed class CaptureJob : IDisposable {
  static Exception Failure(string operation) => new InvalidOperationException(operation+" failed with Win32 error "+Marshal.GetLastWin32Error());
  const int Suspended=4, BelowNormal=0x4000, ExtendedLimitInformation=9, BasicAccountingInformation=1;
  const uint KillOnClose=0x2000;
  IntPtr handle;
  public CaptureJob() {
   handle=CreateJobObject(IntPtr.Zero,null);
   if(handle==IntPtr.Zero)throw Failure("CreateJobObject");
   var limits=new ExtendedLimits();
   limits.basic.flags=KillOnClose;
   if(!SetInformationJobObject(handle,ExtendedLimitInformation,ref limits,Marshal.SizeOf<ExtendedLimits>())){
    var failure=Failure("SetInformationJobObject");
    Dispose();
    throw failure;
   }
  }
  public Info Start(string exe,StringBuilder args,string dir,ref Startup startup) {
   if(!CreateProcess(exe,args,IntPtr.Zero,IntPtr.Zero,false,BelowNormal|Suspended,IntPtr.Zero,dir,ref startup,out Info child))
    throw Failure("CreateProcess");
   if(!AssignProcessToJobObject(handle,child.process) || ResumeThread(child.thread)==uint.MaxValue){
    var failure=Failure("Assign or resume capture process");
    TerminateProcess(child.process,1);
    WaitForSingleObject(child.process,3000);
    CloseHandle(child.thread); CloseHandle(child.process);
    throw failure;
   }
   return child;
  }
  public void Finish(string dir,string desktop,DateTime began) {
   if(!TerminateJobObject(handle,0))throw Failure("TerminateJobObject");
   var timer=Stopwatch.StartNew();
   while(true) {
    if(!QueryInformationJobObject(handle,BasicAccountingInformation,out Accounting info,Marshal.SizeOf<Accounting>(),IntPtr.Zero))
     throw Failure("QueryInformationJobObject");
    if(info.active==0){
     int left=Servers.Finish(desktop,began);
     File.WriteAllText(Path.Combine(dir,"job.tsv"),info.total+"\t"+left+"\n");
     if(left!=0)throw new TimeoutException("Processes are still running on the private desktop.");
     return;
    }
    if(timer.ElapsedMilliseconds>15000)throw new TimeoutException("Isolated child processes are still running.");
    Thread.Sleep(20);
   }
  }
  public void Dispose() {
   if(handle!=IntPtr.Zero)CloseHandle(handle);
   handle=IntPtr.Zero;
  }
 }

 // Windows starts the process of a preview handler itself, outside the job. It
 // is known by the desktop it has open, whose name no other run ever uses.
 static class Servers {
  [DllImport("kernel32")] static extern IntPtr GetCurrentProcess();
  [DllImport("kernel32")] static extern bool DuplicateHandle(IntPtr from,IntPtr handle,IntPtr to,out IntPtr copy,int access,bool inherit,int options);
  [DllImport("ntdll")] static extern int NtQueryInformationProcess(IntPtr process,int kind,IntPtr data,int size,out int needed);
  [DllImport("ntdll")] static extern int NtQueryObject(IntPtr handle,int kind,IntPtr data,int size,out int needed);
  [DllImport("user32",CharSet=CharSet.Unicode,EntryPoint="GetUserObjectInformationW")]
  static extern bool DesktopName(IntPtr desktop,int kind,StringBuilder name,int size,out int needed);
  const int ProcessHandles=51, ObjectType=2, SameAccess=2, UserObjectName=2;
  static bool Holds(IntPtr process,string desktop){
   const int size=1<<20;
   IntPtr handles=Marshal.AllocHGlobal(size), type=Marshal.AllocHGlobal(4096);
   try{
    if(NtQueryInformationProcess(process,ProcessHandles,handles,size,out _)!=0)return false;
    long count=Marshal.ReadInt64(handles);
    for(long i=0;i<count;i++){
     var handle=Marshal.ReadIntPtr(handles,(int)(16+i*40));
     if(!DuplicateHandle(process,handle,GetCurrentProcess(),out IntPtr copy,0,false,SameAccess))continue;
     try{
      if(NtQueryObject(copy,ObjectType,type,4096,out _)!=0)continue;
      if(Marshal.PtrToStringUni(Marshal.ReadIntPtr(type,8),Marshal.ReadInt16(type)/2)!="Desktop")continue;
      var name=new StringBuilder(256);
      if(DesktopName(copy,UserObjectName,name,name.Capacity*2,out _) && name.ToString()==desktop)return true;
     }finally{CloseHandle(copy);}
    }
    return false;
   }finally{Marshal.FreeHGlobal(handles);Marshal.FreeHGlobal(type);}
  }
  static System.Collections.Generic.List<Process> Find(string desktop,DateTime began){
   var found=new System.Collections.Generic.List<Process>();
   foreach(var process in Process.GetProcesses()){
    bool keep=false;
    // Another user's process, or one that has just ended, cannot be opened.
    try{keep=process.Id!=Environment.ProcessId && process.StartTime>=began && Holds(process.Handle,desktop);}
    catch(Win32Exception){}
    catch(InvalidOperationException){}
    if(keep)found.Add(process);else process.Dispose();
   }
   return found;
  }
  // A handler whose preview was closed ends by itself. Office remembers being
  // cut off while it starts, so give every server that chance first. Two empty
  // looks in a row make sure that none was only just being started.
  public static int Finish(string desktop,DateTime began){
   var timer=Stopwatch.StartNew();
   int empty=0;
   while(true){
    var found=Find(desktop,began);
    int count=found.Count;
    foreach(var process in found){
     try{if(timer.ElapsedMilliseconds>6000)process.Kill();}
     catch(Win32Exception){}
     catch(InvalidOperationException){}
     finally{process.Dispose();}
    }
    empty=count==0?empty+1:0;
    if(empty==2 || timer.ElapsedMilliseconds>15000)return count;
    Thread.Sleep(200);
   }
  }
 }

 // This worker never changes display settings or sends global input. Verify
 // ownership again after any previous step that might have closed the app.
 [DllImport("user32",SetLastError=true)] static extern bool AttachThreadInput(int source,int target,bool attach);
 [DllImport("kernel32")] static extern int GetCurrentThreadId();
 [DllImport("user32",SetLastError=true)] static extern bool SetKeyboardState(byte[] state);
 // Only the harness thread on the private desktop and its own child
 // share this key state. Never inject events into the input desktop.
 sealed class Modifiers : IDisposable {
  int thread;
  public int mask {get;private set;}
  public void Set(Info pi, IntPtr h, string combination){
   CheckTarget(pi,h);
   int id=GetWindowThreadProcessId(h,out int pid);
   if(pid!=pi.pid || id==0 || id==GetCurrentThreadId())throw new InvalidOperationException("Invalid test target");
   if(combination=="none"){Dispose();return;}
   byte[] state=new byte[256];
   mask=0;
   foreach(var key in combination.ToLowerInvariant().Split('+')){
    switch(key){
     case "plain":break;
     case "ctrl":state[0x11]=state[0xa2]=0x80;mask|=8;break;
     case "shift":state[0x10]=state[0xa0]=0x80;mask|=4;break;
     case "alt":state[0x12]=state[0xa4]=0x80;break;
     default:throw new ArgumentException("Expected ctrl, shift, alt, plain or none");
    }
   }
   if(thread==0){
    if(!AttachThreadInput(GetCurrentThreadId(),id,true))throw new Exception("Win32 error "+Marshal.GetLastWin32Error());
    thread=id;
   }
   if(id!=thread || !SetKeyboardState(state))throw new Exception("Win32 error "+Marshal.GetLastWin32Error());
  }
  public void Dispose(){
   if(thread==0)return;
   Thread.Sleep(100);
   SetKeyboardState(new byte[256]);
   AttachThreadInput(GetCurrentThreadId(),thread,false);
   thread=0;
   mask=0;
  }
 }
 static void CheckTarget(Info process,IntPtr window){
  if(WaitForSingleObject(process.process,0)!=258 ||
     GetWindowThreadProcessId(window,out int pid)==0 || pid!=process.pid)
   throw new InvalidOperationException("The isolated RSExplorer window is gone.");
 }
 const uint SendFlags=0x23; // SMTO_BLOCK | SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT
 const uint TimeoutMs=5000;
 static void Zoom(Info process,IntPtr window,bool maximize){
  CheckTarget(process,window);
  if(IsZoomed(window)==maximize)return;
  const uint WM_SYSCOMMAND=0x112;
  const int SC_MAXIMIZE=0xf030, SC_RESTORE=0xf120;
  if(WindowCommand(window,WM_SYSCOMMAND,(IntPtr)(maximize?SC_MAXIMIZE:SC_RESTORE),
                   IntPtr.Zero,SendFlags,TimeoutMs,out _)==IntPtr.Zero)
   throw new InvalidOperationException("Private window state change failed or timed out.");
  for(int i=0;i<50 && IsZoomed(window)!=maximize;i++)Thread.Sleep(20);
  CheckTarget(process,window);
  if(IsZoomed(window)!=maximize)throw new InvalidOperationException("Private window did not change state.");
 }
 static double EmulateDpi(Info process,IntPtr window,int percent,double currentScale){
  if(percent<100 || percent>500)throw new ArgumentOutOfRangeException("percent","Expected a scale from 100 to 500.");
  int dpi=(int)Math.Round(percent*96.0/100);
  // Maximizing can fit every tree row and clear its scroll offset. Avoid
  // that side effect when there is no actual DPI transition to emulate.
  if(dpi==(int)Math.Round(currentScale*96))return currentScale;
  // GPUI's maximized WM_DPICHANGED path recomputes bounds from the
  // monitor. Supply a real RECT synchronously, never post a pointer.
  Zoom(process,window,true);
  CheckTarget(process,window);
  if(!IsZoomed(window) || !GetWindowRect(window,out Rect suggested))
   throw new InvalidOperationException("DPI emulation needs a maximized private window.");
  const uint WM_DPICHANGED=0x02e0;
  if(DpiMessage(window,WM_DPICHANGED,(IntPtr)((dpi<<16)|dpi),ref suggested,
                SendFlags,TimeoutMs,out _)==IntPtr.Zero)
   throw new InvalidOperationException("Private DPI change failed or timed out.");
  Zoom(process,window,false);
  return dpi/96.0;
 }
 static Rect SizeClient(Info process,IntPtr window,double width,double height,double scale){
  int w=checked((int)Math.Round(width*scale,MidpointRounding.AwayFromZero));
  int h=checked((int)Math.Round(height*scale,MidpointRounding.AwayFromZero));
  if(w<=0 || h<=0 || w>8192 || h>8192 || (long)w*h>24000000)
   throw new ArgumentOutOfRangeException("client","Invalid capture dimensions.");
  Zoom(process,window,false);
  if(!GetWindowRect(window,out Rect frame) || !GetClientRect(window,out Rect box))
   throw new InvalidOperationException("Cannot measure the private window frame.");
  int frameWidth=frame.r-frame.l-box.r, frameHeight=frame.b-frame.t-box.b;
  // Skip WM_WINDOWPOSCHANGING's monitor-size clamp. A 200% reference
  // can be larger than the monitor backing the private desktop.
  const int flags=0x414; // SWP_NOSENDCHANGING | SWP_NOACTIVATE | SWP_NOZORDER
  if(!SetWindowPos(window,IntPtr.Zero,0,0,w+frameWidth,h+frameHeight,flags))
   throw new InvalidOperationException("Cannot size the private window.");
  Thread.Sleep(500);
  CheckTarget(process,window);
  if(!GetClientRect(window,out box) || box.r!=w || box.b!=h)
   throw new InvalidOperationException($"Expected a {w}x{h} client, received {box.r}x{box.b}.");
  return box;
 }
 static string LaunchArguments(string mode,string path){
  string target="\""+path+"\"";
  switch(mode.ToLowerInvariant()){
   case "folder": return " --no-activate "+target;
   case "session": return "";
   case "home": return " --no-activate --home";
   case "computer": return " --no-activate shell:MyComputerFolder";
   case "gallery": return " --no-activate shell:Gallery";
   case "bin": return " --no-activate shell:RecycleBinFolder";
   case "wine": return " --no-activate --win-e";
   case "select": return " --no-activate --select "+target;
   case "shell": return " --no-activate --shell-open "+target;
   default: throw new ArgumentException("Unexpected launch mode.");
  }
 }
 [DllImport("user32")] static extern IntPtr GetDlgItem(IntPtr dialog,int id);
 static IntPtr FindDialog(IntPtr desk, Info pi, string expected){
  IntPtr dialog=IntPtr.Zero;
  for(int i=0;i<40 && dialog==IntPtr.Zero;i++){
   EnumDesktopWindows(desk,(h,_)=>{
    GetWindowThreadProcessId(h,out int pid);
    if(pid!=pi.pid || !IsWindowVisible(h))return true;
    var name=new StringBuilder(128);
    GetClassName(h,name,name.Capacity);
    if(name.ToString()!="#32770")return true;
    GetWindowText(h,name,name.Capacity);
    if(name.ToString()!=expected)return true;
    dialog=h; return false;
   },IntPtr.Zero);
   Thread.Sleep(50);
  }
  if(dialog==IntPtr.Zero)throw new InvalidOperationException(expected+" prompt did not appear.");
  CheckTarget(pi,dialog);
  return dialog;
 }
 static void CaptureDialog(Info pi, IntPtr dialog, string file){
  CheckTarget(pi,dialog);
  if(!GetWindowRect(dialog,out Rect rect))throw new InvalidOperationException("Could not measure prompt.");
  using(var bmp=new Bitmap(rect.r-rect.l,rect.b-rect.t,PixelFormat.Format32bppRgb)){
   using(var g=Graphics.FromImage(bmp)){var dc=g.GetHdc();try{if(!PrintWindow(dialog,dc,2))throw new Exception("PrintWindow failed");}finally{g.ReleaseHdc(dc);}}
   bmp.Save(file,ImageFormat.Png);
  }
 }
 [DllImport("user32")] static extern int GetMenuItemCount(IntPtr h);
 [DllImport("user32")] static extern uint GetMenuItemID(IntPtr h,int pos);
 [DllImport("user32")] static extern uint GetMenuState(IntPtr h,int item,int flags);
 [DllImport("user32",CharSet=CharSet.Unicode)] static extern int GetMenuString(IntPtr h,int item,StringBuilder label,int length,int flags);
 static void ChooseHostCommand(IntPtr menu,Info pi,string expected){
  // Only invoke explicitly listed view commands supplied by this RSExplorer test process.
  // Never issue Return for a provider verb or for an unidentified selection.
  CheckTarget(pi,menu);
  if(WindowCommand(menu,481,IntPtr.Zero,IntPtr.Zero,2,1000,out IntPtr handle)==IntPtr.Zero || handle==IntPtr.Zero)
   throw new InvalidOperationException("No test menu handle.");
  int count=GetMenuItemCount(handle);
  bool Matches(int index){
   uint id=GetMenuItemID(handle,index);
   var label=new StringBuilder(100);
   GetMenuString(handle,index,label,label.Capacity,1024);
   return id>=0x8000 && id<0xffff && label.ToString()==expected;
  }
  int target=-1;
  for(int i=0;i<count;i++)if(Matches(i)){target=i;break;}
  if(target<0)throw new InvalidOperationException("Missing RSExplorer menu command: "+expected);
  for(int i=0;i<=target+2;i++){
   CheckTarget(pi,menu);
   if((GetMenuState(handle,target,1024)&0x83)==0x80 && Matches(target)){
    PostMessage(menu,256,(IntPtr)13,(IntPtr)1);
    return;
   }
   PostMessage(menu,256,(IntPtr)40,(IntPtr)1);
   Thread.Sleep(105);
  }
  throw new InvalidOperationException("Menu command was not highlighted: "+expected);
 }
 static void ClassicMenu(IntPtr desk,Info pi,string file,string command){
  IntPtr menu=IntPtr.Zero,owner=IntPtr.Zero;
  for(int i=0;i<55 && (menu==IntPtr.Zero || owner==IntPtr.Zero);i++){
   EnumDesktopWindows(desk,(h,_)=>{
    GetWindowThreadProcessId(h,out int pid);
    if(pid!=pi.pid)return true;
    var cls=new StringBuilder(256); GetClassName(h,cls,cls.Capacity);
    if(cls.ToString()=="#32768" && IsWindowVisible(h))menu=h;
    if(cls.ToString()=="RSExplorerClassicMenu")owner=h;
    return true;
   },IntPtr.Zero);
   Thread.Sleep(50);
  }
  if(menu==IntPtr.Zero || owner==IntPtr.Zero)throw new InvalidOperationException("No isolated classic menu.");
  Thread.Sleep(370);
  CheckTarget(pi,owner);
  CaptureDialog(pi,menu,file);
  CheckTarget(pi,menu);
  switch(command){
   case "classic-tab": ChooseHostCommand(menu,pi,"Open in new tab");break;
   case "classic-column": ChooseHostCommand(menu,pi,"Date modified");break;
   case "classic-fit": ChooseHostCommand(menu,pi,"&Size Column to Fit");break;
   case "classic-more": ChooseHostCommand(menu,pi,"&More...");break;
   default: PostMessage(menu,256,(IntPtr)27,(IntPtr)1);break;
  }
  Thread.Sleep(260);
  if(IsWindowVisible(menu)){CheckTarget(pi,owner);PostMessage(owner,31,IntPtr.Zero,IntPtr.Zero);}
  for(int i=0;i<40 && IsWindowVisible(menu);i++)Thread.Sleep(40);
  if(IsWindowVisible(menu))throw new InvalidOperationException("The classic menu stayed open.");
 }
 static void DeclinePrompt(IntPtr desk, Info pi, string file, string expected){
  // Exact title and PID. The only possible response to confirmation is No.
  IntPtr dialog=FindDialog(desk,pi,expected);
  CaptureDialog(pi,dialog,file);
  CheckTarget(pi,dialog);
  // The default dialog is a task dialog and uses TDM_CLICK_BUTTON.
  // Other confirmations are standard message boxes and use WM_COMMAND.
  PostMessage(dialog,expected=="RSExplorer · Default file manager"?1126:0x111,(IntPtr)7,IntPtr.Zero);
  for(int i=0;i<25 && IsWindowVisible(dialog);i++)Thread.Sleep(40);
  if(IsWindowVisible(dialog))throw new InvalidOperationException("Prompt stayed open.");
 }
 static void Columns(IntPtr desk,Info pi,string[] step,string file){
  // Only the private RSExplorer column editor can receive these messages.
  IntPtr dialog=FindDialog(desk,pi,"Choose Details");
  IntPtr list=GetDlgItem(dialog,1001);
  CheckTarget(pi,list);
  var name=new StringBuilder(64);
  GetClassName(list,name,name.Capacity);
  if(name.ToString()!="SysListView32")throw new InvalidOperationException("Expected the details list.");
  int button=0;
  switch(step[1]){
   case "still":CaptureDialog(pi,dialog,file);return;
   case "accept":button=1;break;
   case "cancel":button=2;break;
   case "up":button=1003;break;
   case "down":button=1004;break;
   case "show":button=1006;break;
   case "hide":button=1007;break;
   case "width":
    IntPtr edit=GetDlgItem(dialog,1005);
    CheckTarget(pi,edit);
    if(WindowCommand(edit,177,IntPtr.Zero,(IntPtr)(-1),2,1000,out IntPtr ignored)==IntPtr.Zero)
     throw new InvalidOperationException("Could not select column width.");
    foreach(char c in uint.Parse(step[2]).ToString())PostMessage(edit,0x102,(IntPtr)c,(IntPtr)1);
    break;
   case "next":PostMessage(list,0x100,(IntPtr)40,(IntPtr)1);break;
   case "search":
    foreach(char c in step[2])PostMessage(list,0x102,(IntPtr)c,(IntPtr)1);
    break;
   default:throw new ArgumentException("Unknown Choose Details operation");
  }
  if(button!=0)PostMessage(dialog,0x111,(IntPtr)button,IntPtr.Zero);
  Thread.Sleep(160);
 }
 static IntPtr Route(CaptureJob job,IntPtr desk,string desktop,Info owner,string exe,string dir,string[] a,string file){
  string mode=a[1].ToLowerInvariant();
  string path=a.Length>2?String.Join(",",a,2,a.Length-2):"";
  if(mode=="home" || mode=="wine"){if(path.Length!=0)throw new ArgumentException("Unexpected Home path");}
  else if((mode!="shell" && mode!="select") || path.Contains('"') || !Path.IsPathFullyQualified(path)
           || !(Directory.Exists(path) || (mode=="select" && File.Exists(path))))throw new ArgumentException("Expected an absolute test target");
  var existing=new System.Collections.Generic.HashSet<IntPtr>();
  EnumDesktopWindows(desk,(h,_)=>{GetWindowThreadProcessId(h,out int pid);if(pid==owner.pid)existing.Add(h);return true;},IntPtr.Zero);
  var si=new Startup{cb=Marshal.SizeOf<Startup>(),desktop=desktop};
  var args=new StringBuilder("\""+exe+"\""+LaunchArguments(mode,path).Replace(" --no-activate "," "));
  var timer=Stopwatch.StartNew();
  Info client=job.Start(exe,args,dir,ref si);
  try{
   if(WaitForSingleObject(client.process,5200)!=0)throw new InvalidOperationException("The second launch did not exit.");
   long exited=timer.ElapsedMilliseconds;
   IntPtr added=IntPtr.Zero;
   for(int i=0;i<100 && added==IntPtr.Zero;i++){
    EnumDesktopWindows(desk,(h,_)=>{
      GetWindowThreadProcessId(h,out int pid);GetClientRect(h,out Rect rect);
      if(pid!=owner.pid || existing.Contains(h) || !IsWindowVisible(h) || rect.r<400)return true;
      added=h;return false;
    },IntPtr.Zero);
    if(added==IntPtr.Zero)Thread.Sleep(20);
   }
   if(added==IntPtr.Zero)throw new InvalidOperationException("New window not found in the original process.");
   long visible=timer.ElapsedMilliseconds;
   Thread.Sleep(950);
   var title=new StringBuilder(256);
   GetWindowText(added,title,title.Capacity);
   File.AppendAllText(Path.Combine(dir,"routes.tsv"),String.Join("\t",mode,owner.pid,client.pid,exited,visible,title.ToString())+"\n");
   CaptureDialog(owner,added,file);
   return added;
  }finally{
   if(WaitForSingleObject(client.process,0)!=0)TerminateProcess(client.process,0);
   WaitForSingleObject(client.process,3000);
   CloseHandle(client.process);CloseHandle(client.thread);
  }
 }
 public static void Run(string exe,string dir,string folder,string launch,int width,int height,string steps){
  string name="RSExplorer_"+Guid.NewGuid().ToString("N");
  // A separate desktop still shares the user's wallpaper, files and Shell
  // verbs. Require the child to acknowledge capture mode before sending input.
  string session=Guid.NewGuid().ToString("N");
  string prefix="Local\\RSExplorerCapture_"+session+"_";
  using var ready=new EventWaitHandle(false,EventResetMode.ManualReset,prefix+"ready");
  using var blocked=new EventWaitHandle(false,EventResetMode.ManualReset,prefix+"blocked");
  using var menu=new EventWaitHandle(false,EventResetMode.ManualReset,prefix+"menu");
  using var ordered=new EventWaitHandle(false,EventResetMode.ManualReset,prefix+"ordered");
  using var processed=new EventWaitHandle(false,EventResetMode.AutoReset,prefix+"processed");
  using var job=new CaptureJob();
  var began=DateTime.Now;
  var desk=PrivateDesktop(name);
  Exception error=null;
  var worker=new Thread(()=>{
   Info pi=default;
   try {
    if(!SetThreadDesktop(desk)) throw new Exception("Win32 error " + Marshal.GetLastWin32Error());
    SetThreadDpiAwarenessContext((IntPtr)(-4));
    var si=new Startup{cb=Marshal.SizeOf<Startup>(),desktop=name};
    var args=new StringBuilder("\""+exe+"\""+LaunchArguments(launch,folder));
    var lifetime=Stopwatch.StartNew();
    pi=job.Start(exe,args,dir,ref si);
    IntPtr hwnd=IntPtr.Zero;
    for(int i=0;i<100 && hwnd==IntPtr.Zero;i++){
     Thread.Sleep(100);
     EnumDesktopWindows(desk,(h,_)=>{GetWindowThreadProcessId(h,out int pid); GetClientRect(h,out Rect r); if(pid==pi.pid && IsWindowVisible(h) && r.r>400){hwnd=h;return false;}return true;},IntPtr.Zero);
    }
    if(hwnd==IntPtr.Zero) throw new Exception("No RSExplorer window on isolated desktop");
    if(!ready.WaitOne(0))throw new InvalidOperationException("The target lacks the screenshot command guard. Rebuild RSExplorer before capturing.");
    long visible=lifetime.ElapsedMilliseconds;
    double scale=GetDpiForWindow(hwnd)/96.0;
    SetWindowPos(hwnd,IntPtr.Zero,0,0,(int)(width*scale),(int)(height*scale),0x14);
    Thread.Sleep(1800); GetClientRect(hwnd,out Rect box);
    int n=0; var clock=Stopwatch.StartNew();
    using var mods=new Modifiers();
    // Compare older guarded builds too. Only builds that advertise
    // the marker protocol receive the extra posted message.
    void AfterKey(){
     if(!ordered.WaitOne(0))return;
     CheckTarget(pi,hwnd);
     if(!PostMessage(hwnd,0x8000+0x194,IntPtr.Zero,IntPtr.Zero) || !processed.WaitOne(10000))
      throw new TimeoutException("The test window did not process the preceding key.");
    }
    var routed=new System.Collections.Generic.Stack<IntPtr>();
    foreach(string step in steps.Split(';')){
     if(blocked.WaitOne(0))throw new InvalidOperationException("Capture tried to run a shell command before step "+step+". Action blocked.");
     if(string.IsNullOrWhiteSpace(step))continue;
     string[] a=step.Split(',');
     CheckTarget(pi,hwnd);
     if(a[0]=="right" || a[0]=="rdown")menu.Reset();
     if(a[0]=="menu-ready"){
      if(!menu.WaitOne(10000))throw new TimeoutException("Shell command queries did not finish for the current menu.");
      continue;
     }
     if(a[0]=="route"){
       if(launch.ToLowerInvariant()!="session")throw new ArgumentException("route requires -Launch Session.");
       routed.Push(Route(job,desk,name,pi,exe,dir,a,Path.Combine(dir,(n++).ToString("D2")+"-route.png")));
       continue;
     }
     if(a[0]=="close-route"){
       if(routed.Count==0)throw new InvalidOperationException("No routed test window to close.");
       var other=routed.Pop();
       CheckTarget(pi,other);
       if(other==hwnd || !PostMessage(other,16,IntPtr.Zero,IntPtr.Zero))throw new InvalidOperationException("Unable to close the routed window.");
       var timer=Stopwatch.StartNew();
       while(GetWindowThreadProcessId(other,out int pid)!=0 && pid==pi.pid){
        if(timer.ElapsedMilliseconds>5000)throw new InvalidOperationException("The routed window did not close.");
        Thread.Sleep(16);
       }
       continue;
     }
     if(a[0]=="caption"){
      var text=new StringBuilder(1024);
      if(GetWindowText(hwnd,text,text.Capacity)==0)throw new InvalidOperationException("No window title.");
      File.AppendAllText(Path.Combine(dir,"captions.txt"),text.ToString()+"\n");
      continue;
     }
     if(a[0]=="metrics"){
      using(var p=Process.GetProcessById(pi.pid)){
       var resident=K32GetProcessMemoryInfo(pi.process,out var counters,(uint)Marshal.SizeOf<Counters>())
         ? counters.privateWorking.ToUInt64():0UL;
       File.AppendAllText(Path.Combine(dir,"metrics.tsv"),
        String.Join("\t",visible,lifetime.ElapsedMilliseconds,p.PrivateMemorySize64,p.WorkingSet64,p.Threads.Count,(long)p.TotalProcessorTime.TotalMilliseconds,resident,p.PeakWorkingSet64,p.HandleCount)+"\n");
      }
      continue;
     }
     if(a[0]=="modules"){
      using(var p=Process.GetProcessById(pi.pid))
      using(var file=File.CreateText(Path.Combine(dir,"modules.tsv"))){
       foreach(ProcessModule module in p.Modules)file.WriteLine(module.ModuleName+"\t"+module.ModuleMemorySize);
      }
      continue;
     }
     // Inspect only a non-activating tool window owned by this test's
     // RSExplorer frame. Never redirect mouse input to other windows.
     if(a[0]=="popup" || a[0]=="menu-move" || a[0]=="no-popup" || a[0]=="popup-move" || a[0]=="popup-click"){
      IntPtr popup=IntPtr.Zero;
      EnumDesktopWindows(desk,(h,_)=>{
       if(GetWindowThreadProcessId(h,out int pid)==0 || pid!=pi.pid || !IsWindowVisible(h) ||
          WindowOwner(h,4)!=hwnd || (PopupStyle(h,-20)&0x08000080)!=0x08000080)return true;
       popup=h;return false;
      },IntPtr.Zero);
      if(a[0]=="menu-move"){
       // Asynchronous menu expansion can change the surface beneath
       // this point. Resolve it once, in the owner's client coordinates.
       var pt=new Pt{x=(int)(int.Parse(a[1])*scale),y=(int)(int.Parse(a[2])*scale)};
       var target=hwnd;
       if(popup!=IntPtr.Zero){
        CheckTarget(pi,popup);
        var p=new Pt();var local=pt;
        if(!ClientToScreen(hwnd,ref local) || !ClientToScreen(popup,ref p) || !GetClientRect(popup,out Rect r))
         throw new InvalidOperationException("Cannot locate the popup.");
        local.x-=p.x; local.y-=p.y;
        if(local.x>=0 && local.x<r.r && local.y>=0 && local.y<r.b){target=popup;pt=local;}
       }
       CheckTarget(pi,target);
       PostMessage(target,512,(IntPtr)mods.mask,(IntPtr)((pt.y<<16)|(pt.x&0xffff)));
       continue;
      }
      if(a[0]=="no-popup"){
       if(popup!=IntPtr.Zero)throw new InvalidOperationException("The owned menu did not close.");
       continue;
      }
      if(popup==IntPtr.Zero)throw new InvalidOperationException("No owned file menu.");
      CheckTarget(pi,popup);
      if(!GetClientRect(popup,out Rect rect) || rect.r<=0 || rect.b<=0)throw new InvalidOperationException("Empty owned menu.");
      // The window leaves room for the menu's shadow, as Windows' own do. Read and point at the menu.
      int side=(int)Math.Round(10*scale,MidpointRounding.AwayFromZero), top=(int)Math.Round(2*scale,MidpointRounding.AwayFromZero), foot=(int)Math.Round(18*scale,MidpointRounding.AwayFromZero);
      if(a[0]=="popup"){
       var pt=new Pt();var origin=new Pt();
       if(!ClientToScreen(hwnd,ref origin) || !ClientToScreen(popup,ref pt))throw new InvalidOperationException("Cannot measure the owned menu.");
       var file=(n++).ToString("D2")+"-popup.png";
       File.AppendAllText(Path.Combine(dir,"popup.tsv"),String.Join("\t",file,pt.x+side-origin.x,pt.y+top-origin.y,rect.r-2*side,rect.b-top-foot,pt.x+side,pt.y+top)+"\n");
       using var image=new Bitmap(rect.r,rect.b,PixelFormat.Format32bppRgb);
       using(var graphics=Graphics.FromImage(image)){
        var dc=graphics.GetHdc();
        try{if(!PrintWindow(popup,dc,3))throw new InvalidOperationException("Menu capture failed.");}
        finally{graphics.ReleaseHdc(dc);}
       }
       using var menuOnly=image.Clone(new Rectangle(side,top,rect.r-2*side,rect.b-top-foot),PixelFormat.Format32bppRgb);
       menuOnly.Save(Path.Combine(dir,file),ImageFormat.Png);
      } else {
       int x=side+(int)(int.Parse(a[1])*scale), y=top+(int)(int.Parse(a[2])*scale);
       if(x<0 || x>=rect.r || y<0 || y>=rect.b)throw new InvalidOperationException("Pointer outside menu.");
       var xy=(IntPtr)((y<<16)|x);
       PostMessage(popup,512,(IntPtr)mods.mask,xy);
       if(a[0]=="popup-click"){
        PostMessage(popup,513,(IntPtr)(mods.mask|1),xy);
        PostMessage(popup,514,(IntPtr)mods.mask,xy);
       }
      }
      continue;
     }
     if(a[0]=="dialogs"){
      // Read-only inspection of secondary windows in this test process.
      EnumDesktopWindows(desk,(h,_)=>{
       GetWindowThreadProcessId(h,out int pid);
       if(pid!=pi.pid || h==hwnd || !IsWindowVisible(h))return true;
       var name=new StringBuilder(256);
       GetWindowText(h,name,name.Capacity);
       File.AppendAllText(Path.Combine(dir,"dialogs.txt"),name.ToString()+"\n");
       return true;
      },IntPtr.Zero);
      continue;
     }
     if(a[0]=="classic" || a[0]=="classic-tab" || a[0]=="classic-column" || a[0]=="classic-fit" || a[0]=="classic-more"){
      ClassicMenu(desk,pi,Path.Combine(dir,(n++).ToString("D2")+"-classic.png"),a[0]);continue;
     }
     if(a[0]=="columns"){
      Columns(desk,pi,a,Path.Combine(dir,n.ToString("D2")+"-columns.png"));
      if(a[1]=="still")n++;
      continue;
     }
     if(a[0]=="unavailable"){
      IntPtr dialog=FindDialog(desk,pi,"Location is not available");
      if(IsWindowEnabled(hwnd))throw new InvalidOperationException("Expected modal owner to be disabled.");
      CaptureDialog(pi,hwnd,Path.Combine(dir,n.ToString("D2")+"-owner.png"));
      CaptureDialog(pi,dialog,Path.Combine(dir,(n++).ToString("D2")+"-unavailable.png"));
      PostMessage(dialog,1126,(IntPtr)1,IntPtr.Zero);
      for(int i=0;i<25 && IsWindowVisible(dialog);i++)Thread.Sleep(40);
      if(IsWindowVisible(dialog) || !IsWindowEnabled(hwnd))throw new InvalidOperationException("Location dialog did not release its owner.");
      continue;
     }
     if(a[0]=="decline-default" || a[0]=="decline-rename" || a[0]=="decline-open"){
      string expected=a[0]=="decline-default"?"RSExplorer · Default file manager":a[0]=="decline-open"?"Open items":"Rename";
      DeclinePrompt(desk,pi,Path.Combine(dir,(n++).ToString("D2")+"-declined.png"),expected);
      continue;
     }
     if(a[0]=="origin"){
      // Move only this process's frame on the private desktop. Pixel
      // coordinates make a one-pixel work-area boundary reproducible.
      CheckTarget(pi,hwnd);
      if(a.Length!=3 || !GetWindowRect(hwnd,out var frame))throw new ArgumentException("Expected origin,x,y.");
      var pt=new Pt();
      if(!ClientToScreen(hwnd,ref pt))throw new InvalidOperationException("Cannot locate the client.");
      int x=int.Parse(a[1],CultureInfo.InvariantCulture), y=int.Parse(a[2],CultureInfo.InvariantCulture);
      if(!SetWindowPos(hwnd,IntPtr.Zero,checked(frame.l+x-pt.x),checked(frame.t+y-pt.y),0,0,0x15))
       throw new InvalidOperationException("Cannot position the test frame.");
      Thread.Sleep(138); pt=new Pt();
      if(!ClientToScreen(hwnd,ref pt) || pt.x!=x || pt.y!=y)
       throw new InvalidOperationException("The requested client origin was unavailable.");
      clock.Restart();continue;
     }
     if(a[0]=="dpi" || a[0]=="client"){
      bool dpi=a[0]=="dpi";
      if(a.Length!=(dpi?2:3))throw new ArgumentException("Expected dpi,percent or client,width,height.");
      if(dpi)scale=EmulateDpi(pi,hwnd,int.Parse(a[1],CultureInfo.InvariantCulture),scale);
      double w=dpi?width:double.Parse(a[1],CultureInfo.InvariantCulture);
      double h=dpi?height:double.Parse(a[2],CultureInfo.InvariantCulture);
      box=SizeClient(pi,hwnd,w,h,scale);
      clock.Restart();continue;
     }
     // Exercise active and inactive painting on the private desktop. No activation API.
    if(a[0]=="alt-down" || a[0]=="alt-up"){
     bool down=a[0]=="alt-down";
     mods.Set(pi,hwnd,down?"alt":"none");
     CheckTarget(pi,hwnd);
     if(!PostMessage(hwnd,down?0x104:0x105,(IntPtr)0x12,(IntPtr)(down?0x20380001:unchecked((int)0xC0380001))))throw new Exception("Could not post Alt");
     AfterKey();Thread.Sleep(120);continue;
    }
    if(a[0]=="mods"){mods.Set(pi,hwnd,a[1]);continue;}
     if(a[0]=="active"){PostMessage(hwnd,6,(IntPtr)1,IntPtr.Zero);Thread.Sleep(100);continue;}
     if(a[0]=="escape"){PostMessage(hwnd,256,(IntPtr)27,(IntPtr)1);PostMessage(hwnd,257,(IntPtr)27,IntPtr.Zero);AfterKey();continue;}
     if(a[0]=="drag" || a[0]=="rdrag"){
      int dwell=a.Length==6?int.Parse(a[5]):120;
      if(dwell<0 || dwell>12000)throw new ArgumentOutOfRangeException("drag dwell");
      bool rightDrag=a[0]=="rdrag"; int down=rightDrag?516:513; IntPtr mask=(IntPtr)((rightDrag?2:1)|mods.mask);
      int x=int.Parse(a[1]),y=int.Parse(a[2]),dx=int.Parse(a[3])-x,dy=int.Parse(a[4])-y;
      IntPtr pos(int i)=>(IntPtr)(((int)((y+dy*i/12.0)*scale)<<16)|(int)((x+dx*i/12.0)*scale));
      PostMessage(hwnd,512,(IntPtr)mods.mask,pos(0)); Thread.Sleep(80);
      try {
       PostMessage(hwnd,down,mask,pos(0));
       for(int i=1;i<=12;i++){Thread.Sleep(24);PostMessage(hwnd,512,mask,pos(i));}
       Thread.Sleep(dwell);
       using(var bmp=new Bitmap(box.r,box.b,PixelFormat.Format32bppRgb)){
        using(var g=Graphics.FromImage(bmp)){var dc=g.GetHdc();try{PrintWindow(hwnd,dc,3);}finally{g.ReleaseHdc(dc);}}
        bmp.Save(Path.Combine(dir,(n++).ToString("D2")+"-drag.png"),ImageFormat.Png);
       }
      }finally{PostMessage(hwnd,down+1,(IntPtr)mods.mask,pos(12));}
      clock.Restart();continue;
     }
     if(a[0]=="wait"){Thread.Sleep(int.Parse(a[1]));continue;}
     if(a[0]=="size"){
      SetWindowPos(hwnd,IntPtr.Zero,0,0,(int)(int.Parse(a[1])*scale),(int)(int.Parse(a[2])*scale),0x14);
      Thread.Sleep(500); GetClientRect(hwnd,out box); clock.Restart();continue;
     }
     if(a[0]=="down" || a[0]=="up" || a[0]=="rdown" || a[0]=="rup"){
      var xy=(IntPtr)(((int)(int.Parse(a[2])*scale)<<16)|(int)(int.Parse(a[1])*scale));
      PostMessage(hwnd,512,(IntPtr)mods.mask,xy);
      bool right=a[0].StartsWith("r"),press=a[0].EndsWith("down");
      int key=right?2:1;
      PostMessage(hwnd,(right?516:513)+(press?0:1),(IntPtr)((press?key:0)|mods.mask),xy);
      clock.Restart();continue;
     }
     if(a[0]=="leave"){
      if(!PostMessage(hwnd,0x02a3,IntPtr.Zero,IntPtr.Zero))throw new InvalidOperationException("Could not send WM_MOUSELEAVE.");
      clock.Restart();continue;
     }
     if(a[0]=="wheel" || a[0]=="hwheel" || a[0]=="wheel-only"){
      var pt=new Pt{x=(int)(int.Parse(a[1])*scale),y=(int)(int.Parse(a[2])*scale)};
      int delta=checked((short)(int.Parse(a[3])*120));
      if(a[0]!="wheel-only")PostMessage(hwnd,512,(IntPtr)mods.mask,(IntPtr)((pt.y<<16)|(pt.x&65535)));
      if(!ClientToScreen(hwnd,ref pt))throw new InvalidOperationException("Private window disappeared.");
      PostMessage(hwnd,a[0]=="hwheel"?0x20e:0x20a,(IntPtr)((delta<<16)|mods.mask),(IntPtr)((pt.y<<16)|(pt.x&65535)));
      clock.Restart();continue;
     }
     if(a[0]=="click" || a[0]=="right" || a[0]=="move" || a[0]=="middle" || a[0]=="double" || a[0]=="back" || a[0]=="forward"){
      var xy=(IntPtr)(((int)(int.Parse(a[2])*scale)<<16)|(int)(int.Parse(a[1])*scale));
      PostMessage(hwnd,512,(IntPtr)mods.mask,xy);
      if(a[0]!="move"){
       int side=a[0]=="back"?1:a[0]=="forward"?2:0;
       int m=side!=0?523:a[0]=="right"?516:a[0]=="middle"?519:513;
       int button=side!=0?side*32:m==516?2:m==519?16:1;
       for(int i=0;i<(a[0]=="double"?2:1);i++){
        if(i!=0)Thread.Sleep(65);
        PostMessage(hwnd,m,(IntPtr)((side<<16)|button|mods.mask),xy);
        PostMessage(hwnd,m+1,(IntPtr)((side<<16)|mods.mask),xy);
       }
      }
      clock.Restart();continue;
     }
     if(a[0]=="text"){foreach(char c in a[1])PostMessage(hwnd,258,(IntPtr)c,(IntPtr)1);continue;}
     // Capture navigation from the keystroke itself. "key" waits for a
     // settled UI and can miss the entire first paint of a small folder.
     if(a[0]=="postkey"){
      var vk=(IntPtr)int.Parse(a[1],CultureInfo.InvariantCulture);
      PostMessage(hwnd,256,vk,(IntPtr)1);
      PostMessage(hwnd,257,vk,(IntPtr)unchecked((int)0xc0000001));
      clock.Restart();continue;
     }
     if(a[0]=="enter"){PostMessage(hwnd,256,(IntPtr)13,(IntPtr)1);PostMessage(hwnd,257,(IntPtr)13,IntPtr.Zero);AfterKey();Thread.Sleep(120);continue;}
     // Any virtual key by its number or its Windows name, so a shortcut can be pressed without
     // the window ever holding the keyboard.
    if(a[0]=="key" || a[0]=="syskey"){
     bool sys=a[0]=="syskey";
      int vk;
      switch(a[1].ToUpperInvariant()){
       case "F2": vk=0x71; break;
       case "TAB": vk=0x09; break;
       case "DELETE": vk=0x2E; break;
       case "BACK": vk=0x08; break;
       default: vk=int.Parse(a[1]); break;
      }
     if(vk==0x5D)menu.Reset(); // VK_APPS starts a new keyboard context menu.
     PostMessage(hwnd,sys?260:256,(IntPtr)vk,(IntPtr)(sys?0x20000001:1));
      Thread.Sleep(40);
     PostMessage(hwnd,sys?261:257,(IntPtr)vk,(IntPtr)(sys?unchecked((int)0xE0000001):unchecked((int)0xC0000001)));
      AfterKey();Thread.Sleep(120); continue;
     }
    if(a[0]!="still" && a[0]!="burst")throw new ArgumentException("Unknown step "+a[0]);
    if(!GetClientRect(hwnd,out box) || box.r<=0 || box.b<=0)throw new Exception("No client surface to capture.");
     int count=a[0]=="burst"?int.Parse(a[1]):1;
     for(int j=0;j<count;j++){
      long t=clock.ElapsedMilliseconds;
      using(var bmp=new Bitmap(box.r,box.b,PixelFormat.Format32bppRgb)){
       using(var g=Graphics.FromImage(bmp)){var dc=g.GetHdc();try{if(!PrintWindow(hwnd,dc,3))throw new Exception("PrintWindow failed");}finally{g.ReleaseHdc(dc);}}
       int w=a.Length>=6?(int)(int.Parse(a[4])*scale):box.r, hgt=a.Length>=6?(int)(int.Parse(a[5])*scale):box.b;
       var rect=new Rectangle(a.Length>=6?(int)(int.Parse(a[2])*scale):0,a.Length>=6?(int)(int.Parse(a[3])*scale):0,w,hgt);
       using(var crop=bmp.Clone(rect,bmp.PixelFormat)) crop.Save(Path.Combine(dir,(n++).ToString("D2")+"-"+t+"ms.png"),ImageFormat.Png);
      }
      if(count>1) Thread.Sleep(10);
     }
    }
   } catch(Exception ex){error=ex;} finally {
    // Terminate and account for the entire job once. Waiting on the main
    // process separately could report a timeout while its job was draining.
    try{job.Finish(dir,name,began);}
    catch(Exception cleanup){error=error==null ? cleanup : new AggregateException(error,cleanup);}
    finally{if(pi.process!=IntPtr.Zero){CloseHandle(pi.process);CloseHandle(pi.thread);}}
   }
  });
  const string key="RSEXPLORER_CAPTURE_SESSION";
  string previous=Environment.GetEnvironmentVariable(key);
  try{
   Environment.SetEnvironmentVariable(key,session);
   worker.Start();worker.Join();
  }finally{
   Environment.SetEnvironmentVariable(key,previous);
   CloseDesktop(desk);
  }
  if(error!=null)throw error;
  if(blocked.WaitOne(0))throw new InvalidOperationException("Capture tried to run a shell command. Action blocked.");
 }
}
'@
$local=$env:LOCALAPPDATA
try {
 $env:LOCALAPPDATA=Join-Path $root 'profile'
 [IsolatedRSExplorer]::Run($exe,$root,$fixture,$Launch,$Width,$Height,$Steps)
} finally { $env:LOCALAPPDATA=$local }
Get-ChildItem $root -Filter '*.png' | Select-Object Name,Length
