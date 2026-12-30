 // Combined with isolated.ps1's Win32 declarations and CaptureJob by run.ps1.
 [DllImport("user32")] static extern bool EnumChildWindows(IntPtr h, Each cb,IntPtr data);
 static string Class(IntPtr h){var b=new StringBuilder(200); GetClassName(h,b,b.Capacity);return b.ToString();}
 static string Title(IntPtr h){var b=new StringBuilder(200); GetWindowText(h,b,b.Capacity);return b.ToString();}
 static Bitmap Snap(IntPtr h){
  GetClientRect(h,out Rect r);var b=new Bitmap(r.r,r.b,PixelFormat.Format32bppRgb);
  using(var g=Graphics.FromImage(b)){var dc=g.GetHdc();try{if(!PrintWindow(h,dc,3))throw new Exception("Capture failed");}finally{g.ReleaseHdc(dc);}}
  return b;
 }
 // WORKLOAD
 public static void Run(string exe,string folder,string dir,bool wf,bool probe){
  string name="RSExplorerBench_"+Guid.NewGuid().ToString("N");string session=Guid.NewGuid().ToString("N");
  string prefix="Local\\RSExplorerCapture_"+session+"_";
  using var ready=new EventWaitHandle(false,EventResetMode.ManualReset,prefix+"ready");
  using var blocked=new EventWaitHandle(false,EventResetMode.ManualReset,prefix+"blocked");
  using var job=new CaptureJob();var desk=CreateDesktop(name,IntPtr.Zero,IntPtr.Zero,0,0x1ff,IntPtr.Zero);
  if(desk==IntPtr.Zero)throw new Exception("CreateDesktop failed");
  Exception error=null;var worker=new Thread(()=>{try{
   if(!SetThreadDesktop(desk))throw new Exception("Private desktop unavailable");
   SetThreadDpiAwarenessContext((IntPtr)(-4)); Trial(exe,folder,dir,wf,probe,desk,name,job,ready);
  }catch(Exception ex){error=ex;}});
  string key="RSEXPLORER_CAPTURE_SESSION",old=Environment.GetEnvironmentVariable(key);
  try{if(wf)Environment.SetEnvironmentVariable(key,session);var began=DateTime.Now;worker.Start();worker.Join();job.Finish(dir,name,began);}
  finally{Environment.SetEnvironmentVariable(key,old);CloseDesktop(desk);}
  if(error!=null)throw error;if(blocked.WaitOne(0))throw new Exception("Capture guard blocked an action");
 }
}
