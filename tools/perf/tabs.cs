 public static int TabCycles=1;
 public static bool HomeOpen;
 public static int HomeColumns=1;
 static int TileInk(Bitmap b,int x,int y,int w,int height,bool label,int[] pixels=null){
   // The reference coordinates use 200%. Preserve the 30 by 30 sample
   // grid when reading a 100% surface.
   int n=0,k=0;
   for(int j=y;j<y+height;j+=3)for(int i=x;i<x+w;i+=3){
     var c=b.GetPixel(i*Scale/2,j*Scale/2);
     if(pixels!=null)pixels[k++]=c.ToArgb();
     if(label?c.R>144&&c.G>144&&c.B>144:Math.Max(c.R,Math.Max(c.G,c.B))>113)n++;
   }
   return n;
 }
 static void TabUsage(IntPtr h,Process proc,string folder,string dir,bool wf,int copies){
   string leaf=Path.GetFileName(folder), trace=Path.Combine(dir,"tabs.csv");
   if((leaf!="Basic"&&leaf!="Large") || !Path.IsPathFullyQualified(folder) ||
      File.GetAttributes(folder).HasFlag(FileAttributes.ReparsePoint) ||
      !File.Exists(Path.Combine(folder,"Report 0000-00000 - Monthly inventory and delivery schedule.txt")))
     throw new Exception("Use the ordinary Basic or Large folder from fixture.ps1");
   // Each tab must belong to this window. The Chrome, list and address
   // controls in Explorer may be owned by different threads.
   string suffix=wf?" - RSExplorer":" - File Explorer";
   bool Expected(int count){
     var more=count==1?"":count==2?" and 1 more tab":$" and {count-1} more tabs";
     return Title(h)==leaf+more+suffix;
   }
   var pi=new Info{pid=proc.Id,process=proc.Handle};
   IntPtr Here(){
     CheckTarget(pi,h);
     var t=wf?h:Focus(h);
     if(t==IntPtr.Zero)throw new Exception("No focus");
     CheckTarget(pi,t);
     return t;
   }
   void Chord(int key){
     var t=Here();
     using var m=new Modifiers();m.Set(pi,t,"ctrl");
     Key(t,key);if(!HomeOpen)Thread.Sleep(90);
   }
   bool WaitFor(Func<bool> test,int ms){
     var sw=Stopwatch.StartNew();
     while(!test()&&sw.ElapsedMilliseconds<ms){Thread.Sleep(25);}
     return test();
   }
   var clock=Stopwatch.StartNew();
   if(HomeOpen) {
     int width=(HomeColumns==1?1100:1460)*Scale,height=700*Scale;
     int count=HomeColumns==1?8:14;
     int top=HomeColumns==1?368:382;
     if(HomeColumns==2) {
       // Keep the window frame outside the measured client size. Resize
       // before either timed Ctrl+T so the two columns are already stable.
       CheckTarget(pi,h);
       if(!GetWindowRect(h,out Rect fr)||!GetClientRect(h,out Rect cl)||
          !SetWindowPos(h,IntPtr.Zero,0,0,width+fr.r-fr.l-cl.r,height+fr.b-fr.t-cl.b,0x14))
         throw new Exception("Unable to size the Home test window");
       Thread.Sleep(570);
     }
     string log=Path.Combine(dir,"home.csv");
     File.WriteAllText(log,"cycle,ms,labels,icons,ink,private,commit,finalArtwork\n");
     for(int rep=0;rep<2;rep++){
       if(!Expected(1))throw new Exception("Missing starting tab");
       var samples=new System.Collections.Generic.List<(string Line,int[][] Slots)>();
       int complete=0;
       // Releasing a test modifier waits 100 ms. Start measuring at the
       // key event and sample with Ctrl held so that first paint is visible.
       using(var keys=new Modifiers()){
         var t=Here();
         keys.Set(pi,t,"ctrl");
         clock.Restart();
         Key(t,84);
         do{
           CheckTarget(pi,h);
           if(!Title(h).StartsWith("Home ")){Thread.Sleep(3);continue;}
           int labels=0,icons=0,total=0;
           var slots=new int[count][];
           long captured;
           // Sample visible Quick access tiles. No image of Home or
           // string from a personal file is written to the benchmark folder.
           using(var b=Snap(h)){
             captured=clock.ElapsedMilliseconds;
             if(b.Width!=width||b.Height!=height)throw new Exception("Unexpected geometry on Home");
             for(int i=0;i<count;i++){
               int x=i%HomeColumns*568, y=top+i/HomeColumns*120;
               if(TileInk(b,1074+x,y,224,38,true)>13)labels++;
               slots[i]=new int[30*30];
               int ink=TileInk(b,956+x,y,90,89,false,slots[i]);
               if(ink>=72)icons++;
               total+=ink;
             }
           }
           if(!K32GetProcessMemoryInfo(proc.Handle,out Counters mem,(uint)Marshal.SizeOf<Counters>()))throw new Exception("Home sample failed");
           samples.Add(($"{rep},{captured},{labels},{icons},{total},{mem.privateWorking},{mem.commit}",slots));
           complete=labels==count&&icons==count?complete+1:0;
           if(complete>=4&&captured>520)break;
           Thread.Sleep(5);
         }while(clock.ElapsedMilliseconds<4500);
       }
       if(samples.Count==0)throw new Exception("Missing Home samples");
       var settled=samples[samples.Count-1].Slots;
       foreach(var sample in samples) {
         int matches=0;
         for(int i=0;i<settled.Length;i++){
           int j=0;
           while(j<settled[i].Length && sample.Slots[i][j]==settled[i][j])j++;
           if(j==settled[i].Length)matches++;
         }
         File.AppendAllText(log,sample.Line+","+matches+"\n");
       }
       Thread.Sleep(rep==0?1560:280);
       if(!Title(h).StartsWith("Home "))throw new Exception("Expected a Home tab");
       Chord(87);
       if(!WaitFor(()=>Expected(1),3500))throw new Exception("Folder tab did not return");
       if(complete<4)throw new Exception($"Check Quick access is expanded with at least {count} visible tiles");
       Thread.Sleep(500);
     }
     return;
   }
   void Check(string stage,int count){
     if(!Expected(count))throw new Exception($"Expected {count} tabs at {stage}");
     CheckTarget(pi,h);
     proc.Refresh();
     if(!K32GetProcessMemoryInfo(proc.Handle,out Counters mem,(uint)Marshal.SizeOf<Counters>()))throw new Exception("Tab sample failed");
     using var b=Snap(h);
     if(b.Width!=1100*Scale||b.Height!=700*Scale||Rows(b,false)!=18)throw new Exception("Tab geometry or file names changed");
     int rows=Rows(b,true);
     File.AppendAllText(trace,$"{count},{stage},{clock.ElapsedMilliseconds},{mem.privateWorking},{mem.working},{mem.commit},{(long)proc.TotalProcessorTime.TotalMilliseconds},{proc.Threads.Count},{proc.HandleCount},{rows}\n");
     if(count==1||count==copies||rows!=18||count==2)b.Save(Path.Combine(dir,"tab-"+stage+count+".png"),ImageFormat.Png);
     if(rows!=18)throw new Exception("Wrong file list");
   }
   File.WriteAllText(trace,"tabs,stage,ms,privateRAM,workingSet,commit,cpuMs,threads,handles,icons\n");
   Check("open",1);
   for(int i=2;i<=copies;i++){
     if(!Expected(i-1))throw new Exception("Lost the test folder");
     Chord(84);
     if(!WaitFor(()=>!Title(h).StartsWith(leaf+" "),3500))throw new Exception("New Tab did not open");
     Thread.Sleep(1120);
     Chord(76);
     if(!wf&&!WaitFor(()=>Class(Here())=="InputSiteWindowClass",3600))throw new Exception("Missing address box");
     Thread.Sleep(330);
     var t=Here();
     foreach(char c in folder) PostMessage(t,258,(IntPtr)c,(IntPtr)1);
     Thread.Sleep(340);
     if(t!=Here())throw new Exception("Address box lost focus");
     Key(t,13);
     if(!WaitFor(()=>Expected(i),5400))throw new Exception("No new listing");
     Thread.Sleep(1500);
     Check("open",i);
   }
   Thread.Sleep(1500);
   Check("settled",copies);
   for(int i=copies;i>1;i--){
     if(!Expected(i))throw new Exception("Wrong tab");
     Chord(87);
     if(!WaitFor(()=>Expected(i-1),4000))throw new Exception("Tab did not close");
     Thread.Sleep(750);Check("close",i-1);
   }
   Thread.Sleep(4200);Check("done",1);
 }
