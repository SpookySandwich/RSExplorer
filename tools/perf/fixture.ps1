# Synthetic names only. New directories are never mixed into an existing dataset.
param([string]$Root = "$PSScriptRoot\..\..\target\wf-perf", [switch]$VariedNames)
$ErrorActionPreference='Stop'
$root=[IO.Path]::GetFullPath($Root)
if(Test-Path $Root){throw "Choose a fresh path for the benchmark fixture: $Root"}
Add-Type @'
using System;
using System.IO;
public static class FolderFixture {
 // Fixed seed so a second run has the same mix and sort order.
 static string Name(Random random) {
   var chars=new char[random.Next(17,53)];
   for(int j=0;j<chars.Length;j++){
    chars[j]=(char)((j%9==0?'A':'a')+random.Next(26));
    if(j%9==8 && j<chars.Length-1)chars[j]='-';
   }
   return new string(chars)+".txt";
 }
 public static void Make(string root, bool varied) {
   var random=new Random(26012);
   foreach(string group in new[]{"Basic","Large","Tree"}) {
    if(varied && group!="Large") continue;
    int dirs = group=="Tree"? 500:1;
    int count = group=="Large"?20000:group=="Tree"?60:200;
    for(int j=0;j<dirs;j++) {
     string folder=Path.Combine(root,group);
     if(dirs>1) folder=Path.Combine(folder,"Batch-"+j.ToString("D4"));
     Directory.CreateDirectory(folder);
     for(int i=0;i<count;i++){
      string prefix=(j%50==3 && i==27)?"WfOrchid ":"Report ";
      string name=varied?Name(random):prefix+j.ToString("D4")+"-"+i.ToString("D5")+" - Monthly inventory and delivery schedule.txt";
      using(var f=new FileStream(Path.Combine(folder,name),FileMode.CreateNew,FileAccess.Write)){}
     }
    }
   }
 }
}
'@
[FolderFixture]::Make($root, $VariedNames.IsPresent)
if($VariedNames) {
 "Created Large (20000 varied names) in $root"
} else {
 "Created Basic (200), Large (20000), Tree (500 x 60, 10 WfOrchid hits) in $root"
}
