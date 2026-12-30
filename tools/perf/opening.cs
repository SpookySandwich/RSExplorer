 // Combined with isolated.ps1's Win32 declarations and CaptureJob by opening.ps1.
 // Both programs get the same request and are judged by the same rule: the first
 // sample whose picture is the one the window settles on. Nothing here knows
 // where either of them draws its rows.
 [DllImport("user32")] static extern IntPtr GetDC(IntPtr h);
 [DllImport("user32")] static extern int ReleaseDC(IntPtr h,IntPtr dc);
 [DllImport("gdi32")] static extern IntPtr CreateCompatibleDC(IntPtr dc);
 [DllImport("gdi32")] static extern bool DeleteDC(IntPtr dc);
 [DllImport("gdi32")] static extern bool DeleteObject(IntPtr o);
 [DllImport("gdi32")] static extern IntPtr SelectObject(IntPtr dc,IntPtr o);
 [DllImport("gdi32")] static extern IntPtr CreateDIBSection(IntPtr dc,byte[] info,int usage,out IntPtr bits,IntPtr section,int offset);
 [DllImport("user32")] static extern bool GetGUIThreadInfo(int thread,ref Gui info);
 [DllImport("user32")] static extern bool ShowWindow(IntPtr h,int command);
 [DllImport("user32")] static extern bool IsIconic(IntPtr h);
 [DllImport("user32")] static extern bool EnumChildWindows(IntPtr h,Each cb,IntPtr data);
 [DllImport("user32")] static extern bool ScreenToClient(IntPtr h,ref Pt p);
 [DllImport("kernel32")] static extern bool QueryProcessCycleTime(IntPtr process,out ulong cycles);
 [DllImport("kernel32")] static extern bool QueryThreadCycleTime(IntPtr thread,out ulong cycles);
 [DllImport("kernel32")] static extern IntPtr GetCurrentThread();
 [DllImport("kernel32")] static extern int GetProcessId(IntPtr process);
 [DllImport("kernel32")] static extern bool GetProcessTimes(IntPtr process,out long made,out long ended,out long kernel,out long user);
 [DllImport("kernel32")] static extern IntPtr OpenProcess(int access,bool inherit,int pid);
 [DllImport("ntdll")] static extern int NtQuerySystemInformation(int kind,IntPtr data,int size,out int needed);
 [StructLayout(LayoutKind.Sequential)] struct Gui {public int cb,flags; public IntPtr active,focus,capture,menu,move,caret; public Rect rc;}
 static string Class(IntPtr h){var b=new StringBuilder(200);GetClassName(h,b,b.Capacity);return b.ToString();}
 static string Title(IntPtr h){var b=new StringBuilder(400);GetWindowText(h,b,b.Capacity);return b.ToString();}
 static double Now(){return Stopwatch.GetTimestamp()*1000.0/Stopwatch.Frequency;}

 // Reference cycles run at one rate on every core, so they give processor time
 // far finer than the 15.6 ms steps of GetProcessTimes.
 static double cyclesPerMs=0;
 static void Calibrate(){
  // Another program can take the processor away for a moment, which only ever
  // makes a slice look slower.
  for(int i=0;i<40;i++){
   QueryThreadCycleTime(GetCurrentThread(),out ulong a);double t=Now();
   while(Now()-t<4){}
   double span=Now()-t;QueryThreadCycleTime(GetCurrentThread(),out ulong b);
   cyclesPerMs=Math.Max(cyclesPerMs,(b-a)/span);
  }
 }
 static double Cpu(IntPtr process){return process!=IntPtr.Zero&&QueryProcessCycleTime(process,out ulong c)?c/cyclesPerMs:0;}

 // Other programs go on meanwhile. Each request waits for a moment in which they
 // use little, and its row says how much that was.
 [DllImport("kernel32")] static extern bool GetSystemTimes(out long idle,out long kernel,out long user);
 public static int Busy=100;
 static double load=0;
 static void Quiet(){
  double began=Now();int calm=0;
  while(true){
   GetSystemTimes(out long i,out long k,out long u);Thread.Sleep(150);GetSystemTimes(out long i2,out long k2,out long u2);
   double all=k2-k+u2-u;load=all<=0?0:100*(1-(i2-i)/all);
   calm=load<=Busy?calm+1:0;
   if(calm==2||Now()-began>6000)return;
  }
 }

 // How often the threads of a process were switched to: a program at rest that
 // wakes only to find nothing to do shows here even when its time rounds to 0.
 static System.Collections.Generic.Dictionary<long,uint> Switches(int pid){
  int size=1<<20;
  while(true){
   IntPtr data=Marshal.AllocHGlobal(size);
   try{
    int status=NtQuerySystemInformation(5,data,size,out int needed);
    if(status==unchecked((int)0xC0000004)){size=needed+65536;continue;}
    if(status!=0)throw new Exception("No process list");
    long at=0;
    while(true){
     int next=Marshal.ReadInt32(data,(int)at);
     if(Marshal.ReadIntPtr(data,(int)at+0x50).ToInt64()==pid){
      var found=new System.Collections.Generic.Dictionary<long,uint>();int threads=Marshal.ReadInt32(data,(int)at+4);
      for(int i=0;i<threads;i++){int one=(int)at+0x100+i*0x50;found[Marshal.ReadIntPtr(data,one+0x30).ToInt64()]=(uint)Marshal.ReadInt32(data,one+0x40);}
      return found;
     }
     if(next==0)throw new Exception("The program at rest has ended");
     at+=next;
    }
   }finally{Marshal.FreeHGlobal(data);}
  }
 }
 // One window's client area as 16 x 16 tiles, each kept as a number. Personal
 // names on Home never leave this process.
 const int Tile=16;
 sealed class Shot : IDisposable {
  public int w,h,across,down,backdrop;IntPtr screen,dc,bitmap,old,bits;
  public Shot(int w,int h){
   // Windows draws the material behind the tabs and the address bar, and never
   // twice the same. Only the text and symbols on it are compared.
   this.w=w;this.h=h;backdrop=88*Scale;across=(w+Tile-1)/Tile;down=(h+Tile-1)/Tile;
   var info=new byte[40];BitConverter.GetBytes(40).CopyTo(info,0);BitConverter.GetBytes(w).CopyTo(info,4);BitConverter.GetBytes(-h).CopyTo(info,8);
   info[12]=1;info[14]=32;
   screen=GetDC(IntPtr.Zero);dc=CreateCompatibleDC(screen);bitmap=CreateDIBSection(dc,info,0,out bits,IntPtr.Zero,0);
   if(bitmap==IntPtr.Zero)throw new Exception("No capture surface");
   old=SelectObject(dc,bitmap);
  }
  public unsafe ulong[] Take(IntPtr window){
   if(!PrintWindow(window,dc,3))return null;
   var tiles=new ulong[across*down];
   uint* pixels=(uint*)bits;
   for(int y=0;y<h;y++){
    uint* row=pixels+(long)y*w;int at=y/Tile*across;
    bool glyphs=y<backdrop;
    for(int left=0;left<w;left+=Tile,at++){
     ulong tile=tiles[at];int end=Math.Min(left+Tile,w);
     if(glyphs)for(int x=left;x<end;x++){if((row[x]&0xff)>190&&(row[x]>>8&0xff)>190&&(row[x]>>16&0xff)>190)tile++;}
     else for(int x=left;x<end;x++)tile=(tile^(row[x]&0xffffff))*0x9E3779B97F4A7C15UL;
     tiles[at]=tile;
    }
   }
   return tiles;
  }
  // On the backdrop a tile is the number of its bright points, which moves by a
  // few with the material. Elsewhere it is the picture itself.
  public bool Same(ulong[] a,ulong[] b,int i){return i<backdrop/Tile*across+across?Math.Abs((long)(a[i]-b[i]))<=32:a[i]==b[i];}
  public unsafe void Save(string file){using var b=new Bitmap(w,h,w*4,PixelFormat.Format32bppRgb,bits);b.Save(file,ImageFormat.Png);}
  public void Dispose(){SelectObject(dc,old);DeleteObject(bitmap);DeleteDC(dc);ReleaseDC(IntPtr.Zero,screen);}
 }

 static IntPtr desk;
 static System.Collections.Generic.HashSet<IntPtr> known;
 static bool ours;
 static bool Frame(IntPtr w){return IsWindowVisible(w)&&(ours?Class(w).Contains("Gpui")||Class(w).StartsWith("Zed"):Class(w)=="CabinetWClass")&&GetClientRect(w,out Rect r)&&r.r>380&&r.b>200;}
 static IntPtr NewWindow(double since,double limit){
  while(Now()-since<limit){
   IntPtr found=IntPtr.Zero;
   EnumDesktopWindows(desk,(w,_)=>{if(!known.Contains(w)&&Frame(w)){found=w;return false;}return true;},IntPtr.Zero);
   if(found!=IntPtr.Zero)return found;
   Thread.Sleep(1);
  }
  return IntPtr.Zero;
 }

 public static string Log;
 public static bool Pictures;
 public static string Restless;
 // The parts both programs share: the tabs and bars above, the navigation pane
 // to the left, and what the window is opened for.
 const int Top=138;
 static int Left=0,Right=0,Scale=1;
 static bool Items(int tile,int across,int width){
  int x=tile%across,y=tile/across;
  return y*Tile>=Top*Scale&&x*Tile>=Left*Scale&&(x+1)*Tile<=width-Right*Scale;
 }
 // `list` is the first sample from which the items stay as they settle, `all`
 // the same for the whole window. `seen` is the first with anything in it.
 static void Watch(string app,string what,int round,IntPtr h,double start,double visible,IntPtr helper,string picture,ulong[] before=null){
  GetClientRect(h,out Rect r);
  Scale=(int)GetDpiForWindow(h)/96;
  int grown=0;
  var samples=new System.Collections.Generic.List<(double from,double to,ulong[] tiles)>();
  double last=Now(),moved=last;ulong[] prior=null;
  var shot=new Shot(r.r,r.b);
  GetWindowThreadProcessId(h,out int pid);IntPtr process=OpenProcess(0x1000,false,pid);
  while(Now()-start<9000){
   // Explorer shows its window before it gives it the size it had last.
   GetClientRect(h,out Rect now);
   if(now.r!=r.r||now.b!=r.b){if(++grown>40)throw new Exception(app+" keeps changing its size");r=now;shot.Dispose();shot=new Shot(r.r,r.b);samples.Clear();prior=null;}
   double from=Now();var tiles=shot.Take(h);double to=Now();
   if(tiles!=null){
    bool changed=prior==null;
    for(int i=0;!changed&&i<tiles.Length;i++)changed=!shot.Same(tiles,prior,i);
    if(changed){
     for(int i=0;i<tiles.Length;i++)if(prior==null||Items(i,shot.across,r.r)&&!shot.Same(tiles,prior,i)){moved=to;break;}
     samples.Add((from-start,to-start,tiles));last=to;prior=tiles;
    }
   }
   // Something in Explorer's frame goes on changing for good. Its files do not.
   // On Home the documents can follow the folders after a long pause.
   if(Now()-last>(what.Contains("Home")?3500:1300)||Now()-moved>4000)break;
   Thread.Sleep(1);
  }
  if(picture!=null)shot.Save(picture);
  var final=samples[samples.Count-1].tiles;
  bool Same(ulong[] a,bool items){
   for(int i=0;i<a.Length;i++)if((!items||Items(i,shot.across,shot.w))&&!shot.Same(a,final,i))return false;
   return true;
  }
  double list=-1,all=-1,listFrom=-1,allFrom=-1;
  for(int i=samples.Count-1;i>=0&&Same(samples[i].tiles,true);i--){list=samples[i].to;listFrom=samples[i].from;}
  for(int i=samples.Count-1;i>=0&&Same(samples[i].tiles,false);i--){all=samples[i].to;allFrom=samples[i].from;}
  if(Restless!=null&&samples.Count>3){
   // Where a window that never settles goes on changing.
   var at=new System.Collections.Generic.SortedDictionary<string,int>();
   for(int i=Math.Max(1,samples.Count-30);i<samples.Count;i++)for(int k=0;k<final.Length;k++)
    if(!shot.Same(samples[i].tiles,samples[i-1].tiles,k)){string key=(k%shot.across*Tile)+" "+(k/shot.across*Tile);at[key]=at.TryGetValue(key,out int n)?n+1:1;}
   foreach(var one in at)File.AppendAllText(Restless,$"{app},{what},{round},{one.Key},{one.Value}\n");
  }
  double seen=-1;
  foreach(var s in samples){
   var kinds=new System.Collections.Generic.HashSet<ulong>(s.tiles);
   bool other=before==null;
   if(!other)for(int i=0;!other&&i<s.tiles.Length;i++)other=!shot.Same(s.tiles,before,i);
   if(other&&kinds.Count>shot.across*3){seen=s.to;break;}
  }
  // The small process that only passes the folder on belongs to the request.
  shot.Dispose();
  double cpu=Cpu(process),passed=0,lived=-1;
  if(helper!=IntPtr.Zero&&GetProcessId(helper)!=pid){
   passed=Cpu(helper);
   if(GetProcessTimes(helper,out long made,out long ended,out _,out _)&&ended!=0)lived=(ended-made)/10000.0;
  }
  CloseHandle(process);
  File.AppendAllText(Log,String.Join(",",app,what,round,visible.ToString("F1"),seen.ToString("F1"),list.ToString("F1"),all.ToString("F1"),listFrom.ToString("F1"),samples.Count,(cpu-spent).ToString("F1"),passed.ToString("F1"),lived.ToString("F1"),r.r+"x"+r.b,Scale*100,load.ToString("F0"),start.ToString("F1"),pid)+"\n");
  spent=cpu;
 }
 static double spent;
 static void Measure(string app,string what,int round,double start,string picture,IntPtr helper){
  IntPtr h=NewWindow(start,9000);double visible=Now()-start;
  if(h==IntPtr.Zero)throw new Exception(app+" opened no window for "+what);
  known.Add(h);
  GetWindowThreadProcessId(h,out int pid);
  if(pid!=owner){spent=0;owner=pid;}
  Watch(app,what,round,h,start,visible,helper,picture);
  latest=h;
 }
 static int owner;static IntPtr latest;

 static IntPtr Keys(IntPtr h){
  if(ours)return h;
  var g=new Gui();g.cb=Marshal.SizeOf<Gui>();
  GetGUIThreadInfo(GetWindowThreadProcessId(h,out _),ref g);
  return g.focus==IntPtr.Zero?h:g.focus;
 }
 // No key goes to a window that shows anything but a folder made for this test.
 // Read right before each one: a window can be somewhere else by then.
 public static string[] Mine;
 static void Check(IntPtr h){
  string title=Title(h);int end=title.LastIndexOf(" - ");string shown=end<0?title:title.Substring(0,end);
  int more=shown.IndexOf(" and ");if(more>0)shown=shown.Substring(0,more);
  bool mine=Array.Exists(Mine,path=>Path.GetFileName(path)==shown);
  if(!mine)throw new Exception("The window shows a folder that is not of this test. Nothing was pressed.");
 }
 static void Press(IntPtr h,int key,string held,Action act){
  GetWindowThreadProcessId(h,out int pid);var pi=new Info{pid=pid,process=OpenProcess(0x101000,false,pid)};
  try{
   var to=Keys(h);
   using var m=new Modifiers();m.Set(pi,to,held);
   Check(h);
   pressed=Now();
   bool alt=held=="alt";
   PostMessage(to,alt?0x104:0x100,(IntPtr)key,(IntPtr)(alt?0x20000001:1));
   act();
   PostMessage(to,alt?0x105:0x101,(IntPtr)key,(IntPtr)unchecked((int)(alt?0xE0000001:0xC0000001)));
  }finally{CloseHandle(pi.process);}
 }
 static double pressed;
 static IntPtr List(IntPtr h){
  if(ours)return h;
  IntPtr found=IntPtr.Zero;GetWindowRect(h,out Rect f);
  EnumChildWindows(h,(c,_)=>{GetWindowRect(c,out Rect r);if(Class(c)=="DirectUIHWND"&&IsWindowVisible(c)&&r.l-f.l>=300*Scale){found=c;return false;}return true;},IntPtr.Zero);
  if(found==IntPtr.Zero)throw new Exception("No file list");
  return found;
 }
 // Types where to go into the address bar, and measures from Enter.
 static void Go(IntPtr h,string folder,Action act){
  if(!Array.Exists(Mine,path=>path==folder))throw new Exception("Not a folder of this test");
  Press(h,76,"ctrl",()=>Thread.Sleep(500));
  var to=Keys(h);Check(h);
  foreach(char c in folder)PostMessage(to,0x102,(IntPtr)c,(IntPtr)1);
  Thread.Sleep(900);
  if(to!=Keys(h))throw new Exception("The address bar lost the keyboard");
  Press(h,13,"plain",act);
 }
 // The n-th folder of the list in a tab of its own.
 static void Middle(IntPtr h,int n,Action act){
  var list=List(h);var at=new Pt{x=472*Scale,y=(179+28*(n-1))*Scale};
  ClientToScreen(h,ref at);ScreenToClient(list,ref at);IntPtr xy=(IntPtr)((at.y<<16)|at.x);
  Check(h);
  PostMessage(list,0x200,IntPtr.Zero,xy);Thread.Sleep(60);
  Check(h);pressed=Now();
  PostMessage(list,0x207,(IntPtr)16,xy);PostMessage(list,0x208,IntPtr.Zero,xy);
  act();
 }
 static void Close(IntPtr h){
  PostMessage(h,16,IntPtr.Zero,IntPtr.Zero);
  double t=Now();while(IsWindowVisible(h)&&Now()-t<4000)Thread.Sleep(10);
 }

 static ulong[] Settled(IntPtr h){Scale=(int)GetDpiForWindow(h)/96;GetClientRect(h,out Rect r);using var s=new Shot(r.r,r.b);return s.Take(h);}

 // What a program at rest uses. No picture is taken meanwhile: asking a window
 // for its picture wakes it.
 static void Rest(string app,string what,int round,int pid,int seconds){
  IntPtr process=OpenProcess(0x1000,false,pid);
  try{
   Thread.Sleep(6000);
   double cpu=Cpu(process);var switches=Switches(pid);double t=Now();
   Thread.Sleep(seconds*1000);
   double used=Cpu(process)-cpu,span=(Now()-t)/1000;var after=Switches(pid);long more=0;
   // Threads that ended meanwhile are not in either list. Those that began count from zero.
   foreach(var one in after)more+=one.Value-(switches.TryGetValue(one.Key,out uint old)?old:0);
   K32GetProcessMemoryInfo(process,out Counters m,(uint)Marshal.SizeOf<Counters>());
   File.AppendAllText(Log.Replace(".csv","-rest.csv"),String.Join(",",app,what,round,span.ToString("F1"),used.ToString("F2"),more,after.Count,((ulong)m.privateWorking/1048576.0).ToString("F1"),((ulong)m.commit/1048576.0).ToString("F1"))+"\n");
  }finally{CloseHandle(process);}
 }

 public static void Run(string app,string exe,string[] steps,int round,string dir,bool ownBuild,int left,int right){
  ours=ownBuild;Left=left;Right=right;owner=0;spent=0;latest=IntPtr.Zero;known=new System.Collections.Generic.HashSet<IntPtr>();
  if(cyclesPerMs==0)Calibrate();
  string name="RSExplorerOpening_"+Guid.NewGuid().ToString("N"),session=Guid.NewGuid().ToString("N");
  using var ready=new EventWaitHandle(false,EventResetMode.ManualReset,"Local\\RSExplorerCapture_"+session+"_ready");
  using var blocked=new EventWaitHandle(false,EventResetMode.ManualReset,"Local\\RSExplorerCapture_"+session+"_blocked");
  using var job=new CaptureJob();
  desk=CreateDesktop(name,IntPtr.Zero,IntPtr.Zero,0,0x1ff,IntPtr.Zero);
  if(desk==IntPtr.Zero)throw new Exception("CreateDesktop failed");
  Exception error=null;var began=DateTime.Now;
  var worker=new Thread(()=>{try{
   if(!SetThreadDesktop(desk))throw new Exception("Private desktop unavailable");
   SetThreadDpiAwarenessContext((IntPtr)(-4));
   Steps(app,exe,steps,round,dir,job,name);
  }catch(Exception ex){error=ex;}
  finally{
   foreach(var h in known)if(IsWindowVisible(h))PostMessage(h,16,IntPtr.Zero,IntPtr.Zero);
   Thread.Sleep(500);
  }});
  worker.SetApartmentState(ApartmentState.STA);
  string old=Environment.GetEnvironmentVariable("RSEXPLORER_CAPTURE_SESSION");
  try{
   if(ours)Environment.SetEnvironmentVariable("RSEXPLORER_CAPTURE_SESSION",session);
   worker.Start();worker.Join();
  }finally{
   Environment.SetEnvironmentVariable("RSEXPLORER_CAPTURE_SESSION",old);
   try{job.Finish(dir,name,began);}catch(Exception ex){error??=ex;}
   CloseDesktop(desk);
  }
  if(error!=null)throw error;
  if(blocked.WaitOne(0))throw new Exception("Capture guard blocked an action");
 }

 // start=<folder>       a new process with that folder
 // stay                 the running program without a window, as after sign-in
 // open=<folder>        another program asks the running one for a folder
 // window               Ctrl+N
 // tab                  Ctrl+T
 // next                 Ctrl+Tab
 // enter=<n>            the n-th folder of the list, in the same window
 // go=<folder>          the same through the address bar
 // back                 Backspace
 // middle=<n>           the n-th folder of the list in a new tab, by the middle button
 // close | minimise | rest=<seconds>
 static void Steps(string app,string exe,string[] steps,int round,string dir,CaptureJob job,string name){
  var si=new Startup{cb=Marshal.SizeOf<Startup>(),desktop=name};
  int count=0,resident=0;
  foreach(string step in steps){
   string[] a=step.Split('|');string label=a.Length>1?a[1]:a[0];string[] p=a[0].Split('=');
   string picture=Pictures&&!label.Contains("Home")?Path.Combine(dir,$"{app}-{round}-{count++}-{label.Replace(": ","-").Replace(' ','-')}.png"):null;
   if(p[0]!="rest"&&p[0]!="wait"&&p[0]!="close"&&p[0]!="minimise")Quiet();
   switch(p[0]){
    case "start":case "open":{
     string target="\""+p[1]+"\"";
     var args=new StringBuilder("\""+exe+"\" "+(ours?(p[1]=="::home"?"--home":"--shell-open "+target):"/n,"+(p[1]=="::home"?"shell:::{f874310e-b6b7-47dc-bc84-b9e6b38f5903}":target)));
     double t=Now();Info pi=job.Start(exe,args,dir,ref si);
     Measure(app,label,round,t,picture,pi.process);
     CloseHandle(pi.thread);CloseHandle(pi.process);
     break;}
    case "stay":{
     Environment.SetEnvironmentVariable("RSEXPLORER_COMPARE_STAYS","1");
     try{Info pi=job.Start(exe,new StringBuilder("\""+exe+"\" --default-file-manager"),dir,ref si);resident=pi.pid;owner=pi.pid;CloseHandle(pi.thread);CloseHandle(pi.process);}
     finally{Environment.SetEnvironmentVariable("RSEXPLORER_COMPARE_STAYS",null);}
     Thread.Sleep(2500);
     IntPtr process=OpenProcess(0x1000,false,resident);spent=Cpu(process);CloseHandle(process);
     break;}
    case "window":{
     var from=latest;Press(from,78,"ctrl",()=>Measure(app,label,round,pressed,picture,IntPtr.Zero));
     break;}
    case "tab":case "next":case "back":case "go":case "enter":case "middle":{
     var h=latest;var before=Settled(h);
     IntPtr process=OpenProcess(0x1000,false,owner);spent=Cpu(process);CloseHandle(process);
     void Look()=>Watch(app,label,round,h,pressed,0,IntPtr.Zero,picture,before);
     if(p[0]=="tab")Press(h,84,"ctrl",Look);
     else if(p[0]=="next")Press(h,9,"ctrl",Look);
     else if(p[0]=="back"){if(ours)Press(h,8,"plain",Look);else Press(h,37,"alt",Look);}
     else if(p[0]=="go")Go(h,p[1],Look);
     else if(p[0]=="middle")Middle(h,int.Parse(p[1]),Look);
     else{
      Press(h,0x24,"plain",()=>Thread.Sleep(60));
      for(int i=1;i<int.Parse(p[1]);i++)Press(h,0x28,"plain",()=>Thread.Sleep(40));
      Thread.Sleep(500);before=Settled(h);
      Press(h,13,"plain",Look);
     }
     break;}
    case "wait":Thread.Sleep(int.Parse(p[1]));break;
    case "close":{Close(latest);known.Remove(latest);latest=IntPtr.Zero;foreach(var h in known)if(IsWindowVisible(h))latest=h;Thread.Sleep(700);break;}
    case "minimise":ShowWindow(latest,6);Thread.Sleep(700);if(!IsIconic(latest))throw new Exception("Not minimised");break;
    case "rest":Rest(app,label,round,owner,int.Parse(p[1]));break;
    default:throw new ArgumentException("Unknown step "+step);
   }
   if(p[0]!="rest"&&p[0]!="wait")Thread.Sleep(900);
   if(owner!=0&&p[0]!="stay"){IntPtr process=OpenProcess(0x1000,false,owner);if(process!=IntPtr.Zero){spent=Cpu(process);CloseHandle(process);}}
  }
 }
}
