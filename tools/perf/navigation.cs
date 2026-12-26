 [DllImport("user32")]static extern bool ScreenToClient(IntPtr h,ref Pt p);
 static void Navigate(IntPtr h,IntPtr view,int pid,string dir,bool wf){
   var pt=new Pt{x=472,y=207};ClientToScreen(h,ref pt);ScreenToClient(view,ref pt);
   IntPtr xy=(IntPtr)((pt.y<<16)|pt.x);
   for(int i=0;i<4;i++){
    if(GetWindowThreadProcessId(view,out int owner)==0||owner!=pid)throw new Exception("Unexpected list host");
    if(!Title(h).StartsWith("wf-perf - "))throw new Exception("Navigation must start at fixture root");
    PostMessage(view,512,IntPtr.Zero,xy);PostMessage(view,513,(IntPtr)1,xy);PostMessage(view,514,IntPtr.Zero,xy);Thread.Sleep(70);
    var sw=Stopwatch.StartNew();PostMessage(view,wf?513:515,(IntPtr)1,xy);PostMessage(view,514,IntPtr.Zero,xy);
    long names=-1,icons=-1;int samples=0;
    while(sw.ElapsedMilliseconds<5000){
      using var b=Snap(h);long t=sw.ElapsedMilliseconds;samples++;
      if(Rows(b,false)==18){if(names<0)names=t;if(Rows(b,true)==18){icons=t;b.Save(Path.Combine(dir,"visit"+i+".png"),ImageFormat.Png);break;}}
      Thread.Sleep(5);
    }
    Thread.Sleep(420);
    File.AppendAllText(Path.Combine(dir,"visits.csv"),$"{i},{names},{icons},{samples},{Title(h)}\n");
    if(icons<0||!Title(h).StartsWith("Large - ")){using var b=Snap(h);b.Save(Path.Combine(dir,"failed.png"),ImageFormat.Png);return;}
    if(i==3)return;
    var list=wf?h:Child(h,"DirectUIHWND",300);
    Key(list,8);Thread.Sleep(850);
    if(!Title(h).StartsWith("wf-perf - ")){using var b=Snap(h);b.Save(Path.Combine(dir,"back.png"),ImageFormat.Png);return;}
    view=wf?h:Child(h,"DirectUIHWND",300);
   }
 }
