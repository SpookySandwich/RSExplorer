# How long a window or a folder takes to open, in RSExplorer and in Explorer, on a desktop nobody sees.
# See "Opening windows and folders" in README.md. Uses the desktop and job wrapper of the visual tests.
param(
 [ValidateSet('Cold','Resident','Signin','Folder','Enter','Tabs','Window','Reopen','Rest','RestSignin')][string]$Case='Cold',
 # Two folders with 200 and 20,000 empty files. They are made if they are not there.
 [string]$Root="$PSScriptRoot\..\..\target\rsx-opening", [string]$Out='opening', [int]$Rounds=6,
 [string]$Binary="$PSScriptRoot\..\..\target\release\rsexplorer.exe",
 # More builds of RSExplorer to take turns with, as name=path.
 [string[]]$Also=@(),
 # Only the runs that have this in them, such as Home.
 [string]$Only='', [switch]$NoExplorer, [switch]$DetailsPane,
 # How often each process gets the requests that follow its start, or the step `repeat`.
 [ValidateRange(1,20)][int]$Repeat=1, [int]$RestSeconds=60, [switch]$Pictures, [switch]$Restless,
 # A request waits, for at most 6 seconds, until the whole PC uses no more than this share of its processors.
 [int]$Busy=100,
 # What the file area is compared in: without the navigation pane and the side pane.
 [int]$Left=400, [int]$Right=$(if($DetailsPane){410}else{0})
)
$ErrorActionPreference='Stop'
if($Out -notmatch '^[a-zA-Z0-9_-]+$'){throw 'Use a single run name'}
# Keys go only to a window that shows one of these. No other folder may have their names.
$corpus=[IO.Path]::GetFullPath($Root)
if((Split-Path $corpus -Leaf) -notlike 'rsx-opening*'){throw 'The folder needs a name that begins with rsx-opening'}
$small="$corpus\rsx-opening-200";$large="$corpus\rsx-opening-20000"
foreach($one in @($small,200),@($large,20000)){
 if(Test-Path -LiteralPath $one[0]){if([IO.Directory]::GetFileSystemEntries($one[0]).Count -ne $one[1]){throw "Not the files of this test: $($one[0])"};continue}
 New-Item -ItemType Directory $one[0] | Out-Null
 for($i=0;$i -lt $one[1];$i++){[IO.File]::Create(('{0}\Report 0000-{1:D5} - Monthly inventory and delivery schedule.txt' -f $one[0],$i)).Dispose()}
}
if([IO.Directory]::GetFileSystemEntries($corpus).Count -ne 2){throw 'Expected only the two folders of this test'}
$dir=Join-Path $PSScriptRoot "../../target/perf-results/$Out"
if(Test-Path $dir){throw "Use a fresh output directory. Existing run: $dir"}
$dir=(New-Item -ItemType Directory -Force $dir).FullName
$src=Get-Content "$PSScriptRoot/../compare/isolated.ps1" -Raw
$a=$src.IndexOf('Add-Type -AssemblyName System.Drawing');$b=$src.IndexOf(' // This worker never changes display settings',$a)
if($a -lt 0 -or $b -lt 0){throw 'Cannot locate the isolated desktop helpers'}
$prefix=$src.Substring($a,$b-$a).Replace('BelowNormal|Suspended','Suspended')
$head=$prefix.Substring($prefix.IndexOf('using System;'))+$src.Substring($b,$src.IndexOf(' const uint SendFlags',$b)-$b)
Add-Type -AssemblyName System.Drawing
Add-Type -CompilerOptions '-unsafe','-optimize+' -ReferencedAssemblies @('System.Drawing.Common','System.Drawing.Primitives','System.Runtime.InteropServices','System.ComponentModel.Primitives','Microsoft.Win32.Primitives','System.Threading.Thread','System.Diagnostics.Process','System.Diagnostics.TraceSource','System.Threading','System.Collections','System.Collections.NonGeneric','System.ComponentModel.TypeConverter','System.Private.Windows.Core','System.Private.Windows.GdiPlus') -TypeDefinition ($head+(Get-Content "$PSScriptRoot/opening.cs" -Raw))
$log="$dir\opening.csv"
[IsolatedRSExplorer]::Log=$log;[IsolatedRSExplorer]::Busy=$Busy;[IsolatedRSExplorer]::Pictures=$Pictures.IsPresent
if($Restless){[IsolatedRSExplorer]::Restless="$dir\restless.csv"}
'app,what,round,window_ms,first_ms,items_ms,whole_ms,items_after,samples,cpu_ms,helper_cpu_ms,helper_ms,client,scale,load,at,pid' | Set-Content $log
'app,what,round,seconds,cpu_ms,switches,threads,private_mib,commit_mib' | Set-Content "$dir\opening-rest.csv"
$home_='::home'
# One list of steps is one process. Each of them is explained in opening.cs.
$runs=@(switch($Case){
 'Cold'{,@("start=$small|new process: 200 files");,@("start=$large|new process: 20000 files");,@("start=$home_|new process: Home")}
 'Resident'{,@("start=$small|new process: 200 files",'window|Ctrl+N: 200 files','close',"open=$small|another program opens 200 files",'close',"open=$large|another program opens 20000 files",'close',"open=$home_|another program opens Home",'close')}
 'Window'{,@("start=$small|new process: 200 files",'window|Ctrl+N: 200 files','close')}
 'Signin'{,@('stay',"open=$home_|first window since sign-in: Home");,@('stay',"open=$small|first window since sign-in: 200 files",'close','wait=2500',"open=$small|window after none for 3 s: 200 files",'close','wait=2500',"open=$home_|window after none for 3 s: Home",'close','wait=2500',"open=$large|window after none for 3 s: 20000 files")}
 'Reopen'{,@('stay',"open=$small|first window since sign-in: 200 files",'close','wait=1500','repeat',"open=$home_|window after none for 3 s: Home",'close','wait=1500',"open=$small|window after none for 3 s: 200 files",'close','wait=1500')}
 'Folder'{,@("start=$corpus|parent","go=$large|go to 20000 files",'back|back from 20000 files',"go=$small|go to 200 files",'back|back from 200 files',"go=$large|go to 20000 files again")}
 # Explorer opens a folder with whatever program the user has chosen for that, so these are for RSExplorer alone.
 'Enter'{,@("start=$corpus|parent",'enter=2|Enter on 20000 files','back|back from 20000 files','enter=1|Enter on 200 files','back|back from 200 files')}
 'Tabs'{,@("start=$corpus|parent",'middle=1|new tab: 200 files','next|Ctrl+Tab: the folder with both','middle=2|new tab: 20000 files','next|Ctrl+Tab: the folder with both again','next|Ctrl+Tab: 200 files','next|Ctrl+Tab: 20000 files','tab|Ctrl+T: Home')}
 'Rest'{,@("start=$small|new process: 200 files",'wait=4000',"rest=$RestSeconds|window open",'minimise',"rest=$RestSeconds|minimised")}
 'RestSignin'{,@('stay',"rest=$RestSeconds|no window since sign-in","open=$small|first window",'close','wait=4000',"rest=$RestSeconds|no window after one")}
})
$runs=@($runs | ForEach-Object {
 $one=@($_);$from=[Math]::Max([array]::IndexOf($one,'repeat'),0)+1;$once=@($one[0..($from-1)] | Where-Object {$_ -ne 'repeat'})
 ,@($once+@(if($one.Count -gt $from){for($i=0;$i -lt $Repeat;$i++){$one[$from..($one.Count-1)]}}))
})
[IsolatedRSExplorer]::Mine=@($corpus,$small,$large)
if($Only){$runs=@($runs | Where-Object {($_ -join ' ') -match $Only} | ForEach-Object {,$_});if(!$runs.Count){throw "Nothing in $Case has $Only"}}
$apps=[ordered]@{RSExplorer=(Resolve-Path $Binary).Path}
foreach($one in $Also){$n,$p=$one -split '=',2;$apps[$n]=(Resolve-Path $p).Path}
if(!$NoExplorer -and $Case -notin 'Signin','Reopen','RestSignin','Enter'){$apps['Explorer']="$env:WINDIR\explorer.exe"}
$places=$env:RSEXPLORER_COMPARE_PLACES
($apps.GetEnumerator() | ForEach-Object {"$($_.Key) $((Get-Item $_.Value).VersionInfo.FileVersion) $((Get-FileHash $_.Value).Hash)"}) | Set-Content "$dir\builds.txt"
$local=$env:LOCALAPPDATA
# Explorer remembers what is typed into its address bar. That list belongs to the user.
$typed='HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\TypedPaths'
$saved=@();if(Test-Path $typed){$key=Get-Item $typed;$saved=@($key.Property | ForEach-Object {,@($_,$key.GetValue($_))})}
try{
 # Round 0 warms the file caches and the profiles, and is not counted.
 for($round=0;$round -le $Rounds;$round++){
  $order=@($apps.Keys);if($round%2){[array]::Reverse($order)}
  # Without this the build in the middle of three would always follow the same one.
  if($order.Count -gt 2){$k=$round%$order.Count;$order=@($order[$k..($order.Count-1)])+@(if($k){$order[0..($k-1)]})}
  foreach($app in $order){
   $own=$app -ne 'Explorer'
   $env:LOCALAPPDATA=if($own){"$dir\profile-$app"}else{$local}
   # The pins of a comparison build. Home and new windows are timed with the real ones.
   $env:RSEXPLORER_COMPARE_PLACES=if($own -and $Case -in 'Folder','Enter'){"$small;$large"}else{$null}
   if($own){
    New-Item -ItemType Directory -Force "$env:LOCALAPPDATA\RSExplorer" | Out-Null
    $lines=@('version=1','welcome_complete=true','compact=false');if($DetailsPane){$lines+='side=details'}
    $lines | Set-Content "$env:LOCALAPPDATA\RSExplorer\preferences.txt" -Encoding utf8NoBOM
   }
   foreach($steps in $runs){
    # A posted middle click only selects in Explorer, so it has no second tab to change to.
    if(!$own){$steps=@($steps | Where-Object {$_ -notmatch '^(middle|next)\b'})}
    [IsolatedRSExplorer]::Run($app,$apps[$app],[string[]]$steps,$round,$dir,$own,$Left,$Right)}
  }
 }
}finally{
 if($Case -eq 'Folder' -and $apps['Explorer']){
  if($saved.Count){foreach($n in (Get-Item $typed).Property){Remove-ItemProperty $typed $n};foreach($one in $saved){Set-ItemProperty $typed $one[0] $one[1]}}
  elseif(Test-Path $typed){foreach($n in (Get-Item $typed).Property){Remove-ItemProperty $typed $n}}
 }
 $env:LOCALAPPDATA=$local;$env:RSEXPLORER_COMPARE_PLACES=$places}
function Middle($v){$s=@($v | ForEach-Object {[double]$_} | Sort-Object);$n=$s.Count;if(!$n){return ''};$m=if($n%2){$s[($n-1)/2]}else{($s[$n/2-1]+$s[$n/2])/2};'{0:F0} ({1:F0}-{2:F0})' -f $m,$s[0],$s[-1]}
Import-Csv $log | Where-Object {[int]$_.round -gt 0} | Group-Object what,app,scale | ForEach-Object {
 $g=$_.Group;[pscustomobject]@{what=$g[0].what;app=$g[0].app;scale=$g[0].scale;n=$g.Count;window=Middle $g.window_ms;first=Middle $g.first_ms;items=Middle $g.items_ms;whole=Middle $g.whole_ms;cpu=Middle $g.cpu_ms;helper=Middle $g.helper_ms;load=Middle $g.load}
} | Sort-Object what,app | Tee-Object -Variable table | Format-Table -AutoSize | Out-String -Width 200
if($table){$table | Export-Csv "$dir\summary.csv"}
Import-Csv "$dir\opening-rest.csv" | Where-Object {[int]$_.round -gt 0} | Group-Object what,app | ForEach-Object {
 $g=$_.Group;[pscustomobject]@{what=$g[0].what;app=$g[0].app;n=$g.Count;seconds=$g[0].seconds;cpu_ms=Middle $g.cpu_ms;switches=Middle $g.switches;private_mib=Middle $g.private_mib;commit_mib=Middle $g.commit_mib}
} | Sort-Object what,app | Format-Table -AutoSize | Out-String -Width 200
