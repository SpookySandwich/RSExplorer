 [StructLayout(LayoutKind.Sequential)]struct Gui{public int size,flags;public IntPtr active,focus,capture,menu,move,caret;public Rect rect;}
 [DllImport("user32")]static extern bool GetGUIThreadInfo(int thread,ref Gui info);
 static IntPtr Focus(IntPtr h){Gui info=new Gui{size=Marshal.SizeOf<Gui>()};GetGUIThreadInfo(GetWindowThreadProcessId(h,out _),ref info);return info.focus;}
 static void Key(IntPtr h,int key){PostMessage(h,256,(IntPtr)key,(IntPtr)1);PostMessage(h,257,(IntPtr)key,(IntPtr)unchecked((int)0xc0000001));}
 static void Search(IntPtr h,IntPtr view,int pid,string dir,bool wf,bool probe){
  IntPtr leaf=Focus(h);File.AppendAllText(Path.Combine(dir,"search.log"),"before "+Class(leaf)+"\n");
  if(wf){int xy=(64<<16)|930;PostMessage(h,512,IntPtr.Zero,(IntPtr)xy);PostMessage(h,513,(IntPtr)1,(IntPtr)xy);PostMessage(h,514,IntPtr.Zero,(IntPtr)xy);}else{Key(leaf,114);}Thread.Sleep(350);
  IntPtr input=wf?h:Focus(h);File.AppendAllText(Path.Combine(dir,"search.log"),"after "+Class(input)+"\n");
  if(!wf&&Class(input)!="InputSiteWindowClass"&&!Class(input).Contains("DesktopChildSiteBridge")){
   using(var b=Snap(h))b.Save(Path.Combine(dir,"focus.png"),ImageFormat.Png);throw new Exception("Search did not receive focus");
  }
  if(GetWindowThreadProcessId(input,out int p)==0||p!=pid)throw new Exception("Wrong input window");
  foreach(char c in "WfOrchid")PostMessage(input,258,(IntPtr)c,(IntPtr)1);
  Thread.Sleep(60);
  using(var b=Snap(h)){b.Save(Path.Combine(dir,"query.png"),ImageFormat.Png);if(Ink(b,846,54,63,20)<12)throw new Exception("No text");}
  var sw=Stopwatch.StartNew();Key(input,13);
  int seen=0,frames=0;long first=-1,all=-1,prev=0,beforeAll=-1;
  while(sw.ElapsedMilliseconds<30000){
   using var b=Snap(h);long t=sw.ElapsedMilliseconds;frames++;
   int hits=0;
   for(int row=0;row<10;row++){
    int mark=0;
    for(int y=146+row*48;y<166+row*48;y+=2)for(int x=472;x<535;x+=3){var c=b.GetPixel(x,y);if(c.R>80&&c.G>70&&c.B<60)mark++;}
    if(mark>25)hits++;
   }
   if(hits>0&&first<0)first=t;
   if(hits!=seen){File.AppendAllText(Path.Combine(dir,"search.log"),$"{t} ms {hits} highlighted rows\n");seen=hits;}
   if(hits==10){all=t;beforeAll=prev;break;}
   prev=t;Thread.Sleep(t<600?10:80);
  }
  Thread.Sleep(650);using(var b=Snap(h))b.Save(Path.Combine(dir,"found.png"),ImageFormat.Png);
  File.AppendAllText(Path.Combine(dir,"search.log"),Title(h)+"\n");
  File.WriteAllText(Path.Combine(dir,"timings.csv"),$"{first},{beforeAll},{all},{frames},{seen}\n");
  if(all<0 || !Title(h).Contains("WfOrchid"))throw new Exception("Query failed to return ten highlighted rows");
 }
