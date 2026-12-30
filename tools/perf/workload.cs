 // Probe row ink in a dark Details list at the verified system scale. Never act on paths outside the synthetic tree.
 static int Ink(Bitmap b,int x,int y,int w,int ht){
  int n=0;for(int j=y;j<y+ht;j+=2)for(int i=x;i<x+w;i+=2){var c=b.GetPixel(i,j);if(c.R>105||c.G>105||c.B>105)n++;}return n;
 }
 static int Rows(Bitmap b,bool icons){
  int hit=0;
   for(int i=0;i<18;i++){
     int ink=Ink(b,(icons?404:427)*Scale,(170+28*i)*Scale,(icons?18:180)*Scale,18*Scale);
     if(ink>(icons?4:18)*Scale*Scale)hit++;
   }
  return hit;
 }
 static ulong Stamp(Bitmap b){ulong h=17;for(int j=171;j<189;j+=2)for(int i=458;i<557;i++)h=unchecked(h*31+(ulong)b.GetPixel(i*Scale,j*Scale).R);return h;}
 static IntPtr Child(IntPtr h,string cls,int minY){IntPtr result=IntPtr.Zero;EnumChildWindows(h,(c,_)=>{GetWindowRect(c,out Rect r);if(Class(c)==cls&&IsWindowVisible(c)&&r.l>=minY){result=c;return false;}return true;},IntPtr.Zero);return result;}
 // Keep six photo columns when the Details pane is open on this machine.
 public static int PhotoPane=0,Scale=1,Tabs=0;
 public static bool PhotoMemoryOnly=false,PhotoOpen=false,PhotoVisit=false;
 // NAVIGATE
 // SEARCH
 // TABS
 // RESPONSE
 // PHOTOS
 static void Trial(string exe,string folder,string dir,bool wf,bool probe,IntPtr desk,string name,CaptureJob job,EventWaitHandle ready){
    var si=new Startup{cb=Marshal.SizeOf<Startup>(),desktop=name};
    var initial=PhotoVisit?Path.GetDirectoryName(folder):folder;
    var args=new StringBuilder("\""+exe+"\""+(wf?" --no-activate ":" /n,")+"\""+initial+"\"");
    var timer=Stopwatch.StartNew();Info pi=job.Start(exe,args,dir,ref si);IntPtr h=IntPtr.Zero;int pid=0;
    try{
     while(timer.ElapsedMilliseconds<8000 && h==IntPtr.Zero){
      EnumDesktopWindows(desk,(w,_)=>{
       GetWindowThreadProcessId(w,out int p);GetClientRect(w,out Rect r);
       if(IsWindowVisible(w)&&r.r>380&&(wf?p==pi.pid:Class(w)=="CabinetWClass")){h=w;pid=p;return false;}return true;},IntPtr.Zero);
      if(h==IntPtr.Zero)Thread.Sleep(3);
     }
     long visible=timer.ElapsedMilliseconds;
     if(h==IntPtr.Zero)throw new Exception("No test window on private desktop");
     if(wf&&!ready.WaitOne(1000))throw new Exception("No capture guard");
     using var proc=Process.GetProcessById(pid);
     bool photos=Path.GetFileName(folder)=="wf-photos";
     int scale=Scale;
     if(!proc.ProcessName.Equals(Path.GetFileNameWithoutExtension(exe),StringComparison.OrdinalIgnoreCase)||GetDpiForWindow(h)!=96*scale)
       throw new Exception("Requires "+(96*scale)+" DPI and expected process");
     GetWindowRect(h,out Rect frame);GetClientRect(h,out Rect client);
     int width=(1100+(photos?PhotoPane:0))*scale,height=700*scale;
     SetWindowPos(h,IntPtr.Zero,0,0,width+frame.r-frame.l-client.r,height+frame.b-frame.t-client.b,0x14);
     using var modifiers = new Modifiers();
     if(wf)modifiers.Set(pi,h,"plain");
     if(photos&&PhotoVisit){VisitPhotos(h,dir,wf,proc,initial);return;}
     if(photos&&PhotoOpen){
       if(PhotoMemoryOnly)PhotoResources(h,dir,proc,timer,TimeSpan.Zero);
       else PhotoOpening(h,dir,timer,visible);
       return;
     }
     if(photos){Photos(h,dir,wf,proc);return;}
     // MEMORY
     bool visit=Path.GetFileName(folder)=="wf-perf";
     long names=-1,icons=-1,previous=visible,prior=-1;int samples=0;
     while(timer.ElapsedMilliseconds<8500){
      using var b=Snap(h);long captured=timer.ElapsedMilliseconds;samples++;
      if(b.Width==width&&b.Height==height&&b.GetPixel(652*scale,240*scale).R<90&&Rows(b,false)==(visit?3:18)){
       if(names<0){names=captured;prior=previous;}
       if(Rows(b,true)==(visit?3:18)){icons=captured;b.Save(Path.Combine(dir,"first.png"),ImageFormat.Png);break;}
      }
      previous=captured;Thread.Sleep(6);
     }
     Thread.Sleep(2000);
     GetClientRect(h,out Rect size);
     if(!K32GetProcessMemoryInfo(proc.Handle,out Counters mem,(uint)Marshal.SizeOf<Counters>()))throw new Exception("Memory read failed");
     string info=$"{pi.pid},{pid},{visible},{prior},{names},{icons},{samples},{Title(h)},{GetDpiForWindow(h)},{size.r},{size.b},{mem.privateWorking},{mem.working},{mem.commit}";
     File.WriteAllText(Path.Combine(dir,"result.csv"),info+"\n");
     using var first=Snap(h);first.Save(Path.Combine(dir,"ready.png"),ImageFormat.Png);
     if(probe){EnumChildWindows(h,(child,_)=>{GetWindowRect(child,out Rect r);if(IsWindowVisible(child))File.AppendAllText(Path.Combine(dir,"children.txt"),$"{Class(child)} {child} {r.l},{r.t} {r.r-r.l}x{r.b-r.t}\n");return true;},IntPtr.Zero);}
     if(!Title(h).StartsWith(Path.GetFileName(folder)+" - ")||size.r!=width||size.b!=height||names<0||icons<0)throw new Exception("Unexpected scene: "+info);
     var view=wf?h:Child(h,"DirectUIHWND",300);if(view==IntPtr.Zero)throw new Exception("No file list");
     if(Tabs>1||HomeOpen){
       // Keep the window and the first folder alive between cycles so a
       // fresh process cannot hide growth from opening and closing tabs.
       for(int cycle=1;cycle<=TabCycles;cycle++){
         string target=TabCycles==1?dir:Directory.CreateDirectory(Path.Combine(dir,$"cycle-{cycle:D2}")).FullName;
         TabUsage(h,proc,folder,target,wf,Tabs);
       }
       return;
     }
     if(visit){Navigate(h,view,pid,dir,wf);return;}
     if(Path.GetFileName(folder)=="Tree"){Search(h,view,pid,dir,wf,probe);return;}
     // Keep the wheel over the Name column even with Details open on the right.
     var pt=new Pt{x=520*scale,y=375*scale};ClientToScreen(h,ref pt);
     Action wheel=()=>{if(!PostMessage(view,0x20a,(IntPtr)(-120<<16),(IntPtr)((pt.y<<16)|pt.x)))throw new Exception("wheel failed");};
     // STEP_TEST
     var hash=Stamp(first);var delta=Stopwatch.StartNew();wheel();long changed=-1;
     while(delta.ElapsedMilliseconds<1400){using var b=Snap(h);if(Stamp(b)!=hash){changed=delta.ElapsedMilliseconds;break;}Thread.Sleep(4);}
     Thread.Sleep(450);using(var b=Snap(h))b.Save(Path.Combine(dir,"wheel.png"),ImageFormat.Png);
     double cpu=proc.TotalProcessorTime.TotalMilliseconds;delta.Restart();
     for(int i=0;i<30;i++){while(delta.Elapsed.TotalMilliseconds<i*40)Thread.Sleep(1);wheel();}
     Thread.Sleep(600);long span=delta.ElapsedMilliseconds;cpu=proc.TotalProcessorTime.TotalMilliseconds-cpu;
     using(var b=Snap(h))b.Save(Path.Combine(dir,"end.png"),ImageFormat.Png);
     double idle=proc.TotalProcessorTime.TotalMilliseconds;Thread.Sleep(750);idle=proc.TotalProcessorTime.TotalMilliseconds-idle;
     if(!K32GetProcessMemoryInfo(proc.Handle,out Counters post,(uint)Marshal.SizeOf<Counters>()))throw new Exception("Memory read failed");
     File.WriteAllText(Path.Combine(dir,"result.csv"),info+$",{changed},{cpu:F1},{span},{idle:F1},{post.privateWorking},{post.commit}\n");
    }finally{
     if(h!=IntPtr.Zero && GetWindowThreadProcessId(h,out int owner)!=0 && pid==owner){PostMessage(h,16,IntPtr.Zero,IntPtr.Zero);Thread.Sleep(350);}CloseHandle(pi.thread);CloseHandle(pi.process);
    }
 }
