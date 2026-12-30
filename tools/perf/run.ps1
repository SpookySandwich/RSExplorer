# Uses the same Win32 desktop and job wrapper as the visual tests. No input on the interactive desktop.
param([string]$Root="$PSScriptRoot\..\..\target\wf-perf", [string]$Out='pilot', [int]$Rounds=1, [string[]]$Cases=@('Basic','Large'),[switch]$Probe,[switch]$DetailsPane,[Alias('PhotoScale')][ValidateSet(1,2)][int]$Scale=1,[switch]$PhotoOpen,[switch]$HomeOpen,[ValidateSet(1,2)][int]$HomeColumns=1,[switch]$PhotoVisit,[switch]$FreshPhotos,[switch]$NameOnly,[switch]$Response,[ValidateRange(0,6000)][int]$ScrollSteps=0,[switch]$MemoryOnly,[switch]$SyncWheel,[ValidateRange(2,12)][int]$Tabs,[ValidateRange(1,20)][int]$TabCycles=1,[string]$Baseline,[ValidateRange(0,100)][int]$DelayMs=0)
$ErrorActionPreference='Stop'
if($HomeColumns -ne 1 -and !$HomeOpen){throw 'Use -HomeColumns 2 with -HomeOpen'}
if($HomeOpen -and ($Cases.Count -ne 1 -or $Cases[0] -ne 'Large' -or !$DetailsPane -or $Tabs -or $Response -or $ScrollSteps -or $MemoryOnly -or $SyncWheel)){throw 'Use -HomeOpen with -Cases Large -DetailsPane and no other workload'}
if($TabCycles -gt 1 -and !$Tabs){throw 'Use -TabCycles with -Tabs'}
if($Tabs -and ($Response -or $ScrollSteps -or $MemoryOnly -or $SyncWheel -or ($Cases | Where-Object {$_ -notin 'Basic','Large'}))){throw 'Use -Tabs with Basic or Large and no other workload'}
if($Response -and ($Cases -ne 'Large')){throw 'Use -Response with -Cases Large only'}
if($ScrollSteps -and ($Cases.Count -ne 1 -or $Cases[0] -ne 'Large' -or $Response -or $MemoryOnly -or $SyncWheel)){throw 'Use -ScrollSteps with -Cases Large only'}
if($Scale -ne 1 -and ($Cases -contains 'Visit' -or $Cases -contains 'Tree')){throw 'Visit and Tree require 100% scale'}
if(($FreshPhotos -or $PhotoVisit) -and ($Cases.Count -ne 1 -or $Cases[0] -ne 'Photos')){throw 'Use photo options only with -Cases Photos'}
if($PhotoVisit -and $PhotoOpen){throw 'Measure one of -PhotoVisit or -PhotoOpen at a time'}
if($PhotoVisit -and !$Baseline -and (Test-Path 'HKCU:\Software\RSExplorer\DefaultManagerV1')){throw 'Use -Baseline with -PhotoVisit when the default folder action is redirected'}
if(($PhotoOpen -or $PhotoVisit) -and ($Cases.Count -ne 1 -or $Cases[0] -ne 'Photos' -or $SyncWheel)){throw 'Use -PhotoOpen or -PhotoVisit with -Cases Photos only, separately from -SyncWheel'}
if($Rounds -lt 1){throw 'Rounds must be positive'}
if($Out -notmatch '^[a-zA-Z0-9_-]+$'){ throw 'Use a single run name' }
$corpus=if(!$FreshPhotos){(Resolve-Path -LiteralPath $Root).Path}
$exe=(Resolve-Path "$PSScriptRoot\..\..\target\release\rsexplorer.exe").Path
$dir=Join-Path $PSScriptRoot "../../target/perf-results/$Out"
if(Test-Path $dir){throw "Use a fresh output directory. Existing run: $dir"}
New-Item -ItemType Directory -Force $dir | Out-Null
$dir=(Resolve-Path $dir).Path
$src=Get-Content "$PSScriptRoot/../compare/isolated.ps1" -Raw
$a=$src.IndexOf('Add-Type -AssemblyName System.Drawing');$b=$src.IndexOf(' // This worker never changes display settings',$a)
if($a -lt 0 -or $b -lt 0){throw 'Cannot locate the isolated desktop helpers'}
$prefix=$src.Substring($a,$b-$a).Replace('BelowNormal|Suspended','Suspended')
$head=$prefix.Substring($prefix.IndexOf('using System;'))
$head+=$src.Substring($b,$src.IndexOf(' const uint SendFlags',$b)-$b)
$body=Get-Content "$PSScriptRoot/driver.cs" -Raw
$body=$body.Replace('// WORKLOAD',(Get-Content "$PSScriptRoot/workload.cs" -Raw))
$body=$body.Replace('// SEARCH',(Get-Content "$PSScriptRoot/search.cs" -Raw))
$body=$body.Replace('// NAVIGATE',(Get-Content "$PSScriptRoot/navigation.cs" -Raw))
$body=$body.Replace('// TABS',(Get-Content "$PSScriptRoot/tabs.cs" -Raw))
$body=$body.Replace('// RESPONSE',(Get-Content "$PSScriptRoot/response.cs" -Raw))
if($Response){$body=$body.Replace('// STEP_TEST','if(!String.IsNullOrEmpty(dir)){Response(h,wheel,dir,proc);return;}')}
# --no-activate intentionally skips saved layout. A new private desktop and
# LOCALAPPDATA isolate a normal launch when testing persisted pane geometry.
if($DetailsPane){$body=$body.Replace(' --no-activate ',' ')}
if($ScrollSteps){$body=$body.Replace('// STEP_TEST',"if(!String.IsNullOrEmpty(dir)){ScrollMemory(h,wheel,dir,proc,Stamp(first),$ScrollSteps);return;}")}
if($NameOnly){$body=$body.Replace('foreach(char c in "WfOrchid")','foreach(char c in "name:WfOrchid")')}
$body=$body.Replace('// PHOTOS',(Get-Content "$PSScriptRoot/photos.cs" -Raw))
$body=$body.Replace('// DELAY',"Thread.Sleep($DelayMs);")
if($MemoryOnly){$body=$body.Replace('// MEMORY',@"
if(!String.IsNullOrEmpty(dir)){
 Thread.Sleep(4000);
 if(!K32GetProcessMemoryInfo(proc.Handle,out Counters noCapture,(uint)Marshal.SizeOf<Counters>()))throw new Exception("No memory sample");
 GetClientRect(h,out Rect r);
 if(!Title(h).StartsWith(Path.GetFileName(folder)+" - ")||r.r!=width||r.b!=height)throw new Exception("Unexpected view");
 File.WriteAllText(Path.Combine(dir,"result.csv"),String.Join(",",new object[]{noCapture.privateWorking,noCapture.working,noCapture.commit}));
 using(var b=Snap(h))b.Save(Path.Combine(dir,"verified.png"),ImageFormat.Png);
 return;
}
"@)}
if($SyncWheel){$body=$body.Replace('!PostMessage(view,0x20a,(IntPtr)(-120<<16),(IntPtr)((pt.y<<16)|pt.x))','WindowCommand(view,0x20a,(IntPtr)(-120<<16),(IntPtr)((pt.y<<16)|pt.x),0x23,3000,out _)==IntPtr.Zero')}
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies @('System.Drawing.Common','System.Drawing.Primitives','System.Runtime.InteropServices','System.ComponentModel.Primitives','Microsoft.Win32.Primitives','System.Threading.Thread','System.Diagnostics.Process','System.Diagnostics.TraceSource','System.Threading','System.Collections','System.Collections.NonGeneric','System.ComponentModel.TypeConverter','System.Private.Windows.Core','System.Private.Windows.GdiPlus') -TypeDefinition ($head+$body)
if($DetailsPane){[IsolatedRSExplorer]::PhotoPane=410}
[IsolatedRSExplorer]::Scale=$Scale
[IsolatedRSExplorer]::Tabs=$Tabs
[IsolatedRSExplorer]::TabCycles=$TabCycles
[IsolatedRSExplorer]::HomeOpen=$HomeOpen.IsPresent
[IsolatedRSExplorer]::HomeColumns=$HomeColumns
[IsolatedRSExplorer]::PhotoOpen=$PhotoOpen.IsPresent
[IsolatedRSExplorer]::PhotoVisit=$PhotoVisit.IsPresent
[IsolatedRSExplorer]::PhotoMemoryOnly=$MemoryOnly.IsPresent
$local=$env:LOCALAPPDATA
try {
 foreach($case in $Cases){
  if($case -notin 'Basic','Large','Tree','Visit','Photos'){throw 'Unknown workload'}
  $folder=if($FreshPhotos){$dir}elseif($PhotoVisit){
    $children=@(Get-ChildItem -LiteralPath $corpus -Force)
    if($children.Count -ne 1 -or !$children[0].PSIsContainer -or $children[0].LinkType -or $children[0].Name -cne 'wf-photos'){throw 'Pass -Root with only the generated wf-photos directory or use -FreshPhotos'}
    if(!(Test-Path -LiteralPath "$corpus\wf-photos\Study-180.png" -PathType Leaf)){throw 'Expected a photo fixture'}
    $children[0].FullName
  }elseif($case -eq 'Photos'){Join-Path (Split-Path $corpus -Parent) 'wf-photos'}else{Join-Path $corpus $case}
  if($case -eq 'Visit'){
   if(Test-Path 'HKCU:\Software\RSExplorer\DefaultManagerV1'){throw 'Skip Visit while folder opens are redirected to RSExplorer'}
   foreach($entry in (Get-ChildItem -LiteralPath $corpus -Force)){
    if(!$entry.PSIsContainer -or $entry.LinkType){throw 'Expected only ordinary folders'}
   }
   if((Split-Path $corpus -Leaf) -ne 'wf-perf' -or ((Get-ChildItem $corpus -Force | Sort-Object Name).Name -join ',') -ne 'Basic,Large,Tree'){throw 'Expected only fixture folders'}
   $folder=$corpus
  }
  if(!(Test-Path (Join-Path $folder 'Batch-0003\WfOrchid 0003-00027 - Monthly inventory and delivery schedule.txt')) -and $case -eq 'Tree'){throw 'Expected synthetic fixture'}
  if(!(Test-Path -LiteralPath $folder -PathType Container)){throw 'Missing fixture folder'}
  for($round=0;$round -lt $Rounds;$round++){
   $apps=if($round%2 -eq 0){'Explorer','RSExplorer'}else{'RSExplorer','Explorer'}
   if($Baseline){$apps=if($round%2 -eq 0){'Previous','RSExplorer'}else{'RSExplorer','Previous'}}
   $layout = if($DetailsPane){"`nside=details"}else{''}
   foreach($app in $apps){
    $sub=Join-Path $dir "$case-$round-$app";New-Item -ItemType Directory -Force $sub|Out-Null
    if($FreshPhotos){
     # Separate files for every run. The second app must not inherit the
     # thumbnails Windows generated for the first one.
     $folder=Join-Path $sub 'Visit\wf-photos'
     & "$PSScriptRoot/photos.ps1" -Root $folder
    }
    $env:LOCALAPPDATA=if($app -ne 'Explorer'){Join-Path $dir "profile-$app"}else{$local}
    if($app -ne 'Explorer'){New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\RSExplorer" | Out-Null; "version=1$layout" | Set-Content "$env:LOCALAPPDATA\RSExplorer\preferences.txt" -Encoding utf8NoBOM}
    $appExe=if($app -eq 'Previous'){(Resolve-Path $Baseline).Path}elseif($app -ne 'Explorer'){$exe}else{"$env:WINDIR\explorer.exe"}
    [IsolatedRSExplorer]::Run($appExe,$folder,$sub,$app -ne 'Explorer',$Probe.IsPresent)
    Get-Content "$sub/result.csv"
   }
  }
 }
} finally { $env:LOCALAPPDATA=$local }
