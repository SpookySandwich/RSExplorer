 // Single-notch response sampling, separate from the uninstrumented burst CPU trial.
 // PrintWindow can wait for the target to paint. Time the existing samples
 // separately, including the one with no further input after the list settles.
 static Bitmap TimedSnap(IntPtr h, out long microseconds){
  long start=Stopwatch.GetTimestamp();
  Bitmap image=Snap(h);
  microseconds=(Stopwatch.GetTimestamp()-start)*1000000/Stopwatch.Frequency;
  return image;
 }
 static void Response(IntPtr h,Action wheel,string dir,Process proc){
  var rows=new StringBuilder();using var before=Snap(h);ulong last=Stamp(before);
  rows.AppendLine("step,first_ms,captures,icons_first,icons_final,private_bytes,commit_bytes,first_capture_us,settled_capture_us");
  for(int i=0;i<36;i++){
   long change=-1,firstCapture=-1;int captures=0,icons=0;var clock=Stopwatch.StartNew();wheel();
   // DELAY
   while(clock.ElapsedMilliseconds<1200){
    using var b=TimedSnap(h,out long duration);
    if(captures++==0)firstCapture=duration;
    long t=clock.ElapsedMilliseconds;
    if(Stamp(b)!=last){change=t;icons=Rows(b,true);break;}
    Thread.Sleep(3);
   }
   long wait=130-clock.ElapsedMilliseconds;
   if(wait>0)Thread.Sleep((int)wait);
   using var settled=TimedSnap(h,out long settledCapture);last=Stamp(settled);
   if(i==35)settled.Save(Path.Combine(dir,"last.png"),ImageFormat.Png);
   if(!K32GetProcessMemoryInfo(proc.Handle,out Counters m,(uint)Marshal.SizeOf<Counters>()))throw new Exception("No memory sample");
   rows.AppendLine($"{i},{change},{captures},{icons},{Rows(settled,true)},{m.privateWorking},{m.commit},{firstCapture},{settledCapture}");
  }
  File.WriteAllText(Path.Combine(dir,"steps.csv"),rows.ToString());
  Thread.Sleep(2500);
  if(!K32GetProcessMemoryInfo(proc.Handle,out Counters after,(uint)Marshal.SizeOf<Counters>()))throw new Exception("No idle sample");
  File.WriteAllText(Path.Combine(dir,"idle.csv"),$"{after.privateWorking},{after.commit}\n");
 }
 // Sample the child process between wheel messages. PrintWindow can force a dependent
 // paint, so only capture at the endpoints. Confirm the two crops cover the same rows.
 static void ScrollMemory(IntPtr h,Action wheel,string dir,Process proc,ulong first,int steps){
  var rows=new StringBuilder("step,elapsed_ms,private_bytes,commit_bytes,cpu_ms\n");
  var cpu=proc.TotalProcessorTime;var clock=Stopwatch.StartNew();
  void Sample(int step){
   if(!K32GetProcessMemoryInfo(proc.Handle,out Counters m,(uint)Marshal.SizeOf<Counters>()))throw new Exception("No memory sample");
   long spent=(long)(proc.TotalProcessorTime-cpu).TotalMilliseconds;
   rows.AppendLine($"{step},{clock.ElapsedMilliseconds},{m.privateWorking},{m.commit},{spent}");
  }
  Sample(0);
  for(int i=1;i<=steps;i++){
   wheel();Thread.Sleep(40);Sample(i);
  }
  Thread.Sleep(1500);Sample(steps+1);
  using var end=Snap(h);
  end.Save(Path.Combine(dir,"last.png"),ImageFormat.Png);
  if(Stamp(end)==first||Rows(end,false)!=18||Rows(end,true)!=18)throw new Exception("Scroll failed or final rows incomplete");
  File.WriteAllText(Path.Combine(dir,"scroll.csv"),rows.ToString());
 }
