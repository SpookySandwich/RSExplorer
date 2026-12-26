 static bool PhotoColor(Color c,int n) =>
   Math.Abs(c.R-(195+n*7%60))<3 && Math.Abs(c.G-(25+n*11%70))<3 && Math.Abs(c.B-(80+n*5%70))<3;
 static bool PhotoAt(Bitmap frame,int cell,int id){
   // Sample inside the colored matte, away from the white border and number.
   int x=423+113*(cell%6),y=163+(Scale==2?118:117)*(cell/6);
   return PhotoColor(frame.GetPixel(x*Scale,y*Scale),id);
 }
 // Keep the original 24-cell study comparable and track the partially
 // visible bottom row separately. At both scales the probe lands on the matte.
 static int PhotoCount(Bitmap frame,int first,int count=30){
   int shown=0;
   for(int i=0;i<count;i++)if(PhotoAt(frame,i,first+i))shown++;
   return shown;
 }
 // Four complete rows of captions fit. The fifth row shows image pixels
 // above the status bar, but its captions are outside the viewport.
 static bool PhotoNames(Bitmap frame){
   int s=Scale;
   for(int n=0;n<24;n++){
     int x=(413+113*(n%6))*s, y=(241+(116+s)*(n/6))*s;
     int ink=Ink(frame,x,y,78*s,15*s);
     if(ink<31*s*s || ink>110*s*s)return false;
   }
   return true;
 }
 static void VisitPhotos(IntPtr h,string dir,bool wf,Process proc,string initial){
   // The parent contains only one synthetic folder. Never open a file by
   // coordinates in a general-purpose directory or outside the test host.
   Thread.Sleep(1800);
   var view=wf?h:Child(h,"DirectUIHWND",300);
   if(view==IntPtr.Zero||GetWindowThreadProcessId(view,out int owner)==0||owner!=proc.Id||
      !Title(h).StartsWith(Path.GetFileName(initial)+" - ")||Directory.GetFileSystemEntries(initial).Length!=1||
      !Directory.Exists(Path.Combine(initial,"wf-photos")))throw new Exception("Unexpected photo parent");
   using(var b=Snap(h)){
     b.Save(Path.Combine(dir,"parent.png"),ImageFormat.Png);
     if(b.Width!=(1100+PhotoPane)*Scale||b.Height!=700*Scale||PhotoNames(b)||
        Ink(b,427*Scale,169*Scale,86*Scale,19*Scale)<24*Scale)
       throw new Exception("Expected a single folder in Details view");
   }
   var pt=new Pt{x=461*Scale,y=179*Scale};
   if(!ClientToScreen(h,ref pt)||!ScreenToClient(view,ref pt))throw new Exception("Folder coordinates unavailable");
   var xy=(IntPtr)((pt.y<<16)|pt.x);
   void Click(bool second){
     if(!PostMessage(view,second&&!wf?515:513,(IntPtr)1,xy)||!PostMessage(view,514,IntPtr.Zero,xy))
       throw new Exception("Folder click failed");
   }
   PostMessage(view,512,IntPtr.Zero,xy);
   Click(false);Thread.Sleep(70);
   var cpu=proc.TotalProcessorTime;
   var timer=Stopwatch.StartNew();
   Click(true);
   if(PhotoMemoryOnly)PhotoResources(h,dir,proc,timer,cpu);
   else PhotoOpening(h,dir,timer,0);
 }
 static void PhotoResources(IntPtr h,string dir,Process proc,Stopwatch timer,TimeSpan cpu){
   // Keep the monitored interval free of PrintWindow. A private desktop
   // does not imply that the Windows thumbnail and file caches are cold.
   var trace=new StringBuilder("elapsed_ms,private_bytes,working_bytes,commit_bytes,cpu_ms,threads\n");
   string row=null;
   for(;;){
     proc.Refresh();
     if(!K32GetProcessMemoryInfo(proc.Handle,out Counters m,(uint)Marshal.SizeOf<Counters>()))throw new Exception("Photo resources unavailable");
     long now=timer.ElapsedMilliseconds;
     row=$"{now},{m.privateWorking},{m.working},{m.commit},{(long)(proc.TotalProcessorTime-cpu).TotalMilliseconds},{proc.Threads.Count}";
     trace.AppendLine(row);
     if(now>=4000)break;
     Thread.Sleep(50);
   }
   File.WriteAllText(Path.Combine(dir,"opening-usage.csv"),trace.ToString());
   using var b=Snap(h);
   b.Save(Path.Combine(dir,"complete.png"),ImageFormat.Png);
   if(b.Width!=(1100+PhotoPane)*Scale||b.Height!=700*Scale||!PhotoNames(b)||PhotoCount(b,1)!=30)
     throw new Exception("Expected 30 correct previews at the end of the test");
   File.WriteAllText(Path.Combine(dir,"result.csv"),row+"\n");
 }
 static void PhotoOpening(IntPtr h,string dir,Stopwatch timer,long visible){
   long prior=visible,previous=visible,names=-1,full=-1;
   int first=-1,samples=0;
   var trace=new StringBuilder("ms,captions,previews\n");
   Bitmap labeled=null,complete=null;
   try{
     while(timer.ElapsedMilliseconds<9500){
       using var b=Snap(h);
       long now=timer.ElapsedMilliseconds;
       samples++;
       if(b.Width==(1100+PhotoPane)*Scale && b.Height==700*Scale){
         bool text=PhotoNames(b);
         int count=PhotoCount(b,1);
         trace.AppendLine($"{now},{(text?1:0)},{count}");
         if(text && names<0){
           prior=previous;names=now;first=count;labeled=(Bitmap)b.Clone();
         }
         if(text && count==30){
           full=now;
           complete=(Bitmap)b.Clone();
           break;
         }
       }
       previous=now;
       Thread.Sleep(4);
     }
     File.WriteAllText(Path.Combine(dir,"opening.csv"),trace.ToString());
     if(labeled!=null)labeled.Save(Path.Combine(dir,"names.png"),ImageFormat.Png);
     if(complete==null)throw new Exception("Did not see all photo captions and previews at the expected scale");
     complete.Save(Path.Combine(dir,"complete.png"),ImageFormat.Png);
     File.WriteAllText(Path.Combine(dir,"result.csv"),
       "visible_ms,previous_ms,names_ms,first_visible,all_visible_ms,samples\n"+
       $"{visible},{prior},{names},{first},{full},{samples}\n");
   }finally{labeled?.Dispose();complete?.Dispose();}
 }
 static void Photos(IntPtr h,string dir,bool wf,Process proc){
   Thread.Sleep(2200);
   for(int n=0;n<24;n++){
     using var check=Snap(h);
     if(PhotoCount(check,1)==30)break;
     Thread.Sleep(250);
   }
   using(var b=Snap(h)){
     b.Save(Path.Combine(dir,"photos.png"),ImageFormat.Png);
     if(b.Width!=(1100+PhotoPane)*Scale || b.Height!=700*Scale || PhotoCount(b,1)!=30)
       throw new Exception("Requires the first 30 numbered previews in a 6 x 5 grid. Check -DetailsPane.");
   }
   var view=wf?h:Child(h,"DirectUIHWND",300);
   if(view==IntPtr.Zero)throw new Exception("No file list");
   var pt=new Pt{x=520*Scale,y=375*Scale};
   if(!ClientToScreen(h,ref pt))throw new Exception("Missing photo viewport");
   var rows=new StringBuilder("step,first_change_ms,all_ms,first_id,first_count,min_count,first_visible,min_visible,all_visible_ms\n");
   var usage=new StringBuilder("step,elapsed_ms,private_bytes,commit_bytes,cpu_ms\n");
   var cpu=proc.TotalProcessorTime;
   var timer=Stopwatch.StartNew();
   void Sample(int step){
     if(!K32GetProcessMemoryInfo(proc.Handle,out Counters m,(uint)Marshal.SizeOf<Counters>()))throw new Exception("No photo memory sample");
     usage.AppendLine($"{step},{timer.ElapsedMilliseconds},{m.privateWorking},{m.commit},{(long)(proc.TotalProcessorTime-cpu).TotalMilliseconds}");
   }
   Sample(-1);
   int prior=1;
   for(int i=0;i<7;i++){
     // The first notch reveals two complete new rows at the top. The
     // following notches advance three rows. Check all IDs, including on
     // the first changed frame, so recycled or empty tiles cannot pass.
     int expected=13+18*i;
     var sw=Stopwatch.StartNew();
     if(!PostMessage(view,0x20a,(IntPtr)(-120<<16),(IntPtr)((pt.y<<16)|pt.x)))throw new Exception("wheel failed");
     if(PhotoMemoryOnly){
       // PrintWindow can force a repaint. Keep the measured interval free
       // of captures and check the final position after the last sample.
       Thread.Sleep(305);
       Sample(i);
       continue;
     }
     long change=-1,all=-1,complete=-1;
     int min=24,initial=-1,firstVisible=-1,minVisible=30;
     Bitmap early=null;
     while(sw.ElapsedMilliseconds<3500){
       using var b=Snap(h);
       long t=sw.ElapsedMilliseconds;
       if(!PhotoAt(b,0,prior)){
         int visible=PhotoCount(b,expected);
         int shown=visible==30?24:PhotoCount(b,expected,24);
         if(change<0){change=t;initial=shown;firstVisible=visible;early=(Bitmap)b.Clone();}
         min=Math.Min(min,shown);
         minVisible=Math.Min(minVisible,visible);
         if(all<0 && shown==24)all=t;
         if(visible==30){complete=t;break;}
       }
       Thread.Sleep(3);
     }
     if(early!=null){using(early)early.Save(Path.Combine(dir,"first"+i+".png"),ImageFormat.Png);}
     Thread.Sleep(240);
     using(var b=Snap(h)){
       b.Save(Path.Combine(dir,"step"+i+".png"),ImageFormat.Png);
       if(complete<0 || PhotoCount(b,expected)!=30)throw new Exception("Incomplete preview grid starting at "+expected);
     }
     rows.AppendLine($"{i},{change},{all},{expected},{initial},{min},{firstVisible},{minVisible},{complete}");
     prior=expected;
     Sample(i);
   }
   Thread.Sleep(1500);
   Sample(7);
   if(PhotoMemoryOnly){
     using var b=Snap(h);
     b.Save(Path.Combine(dir,"last.png"),ImageFormat.Png);
     if(PhotoCount(b,121)!=30)throw new Exception("Incorrect final photo position");
   }
   File.WriteAllText(Path.Combine(dir,"photo-usage.csv"),usage.ToString());
   File.WriteAllText(Path.Combine(dir,"photos.csv"),rows.ToString());
   File.WriteAllText(Path.Combine(dir,"result.csv"),Title(h)+"\n");
 }
