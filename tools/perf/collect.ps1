# Collate the named batches in README. The output contains numbers and synthetic labels only.
param([string]$Results="$PSScriptRoot/../../target/perf-results",[string]$Output="$PSScriptRoot/results")
$ErrorActionPreference='Stop'
New-Item -ItemType Directory -Force $Output | Out-Null
function Read-TrialLines($file,$columns){
 $lines=Get-Content -LiteralPath $file
 foreach($line in $lines){$parts=$line.Split(',');if($parts.Count -ne $columns){throw "Bad record $file"}; ,$parts}
}
Add-Type -AssemblyName System.Drawing
$records=foreach($batch in 'paired','wheel','delayed','sweep','nameonly','alternate','photos','memory'){
 foreach($folder in Get-ChildItem "$Results/$batch" -Directory | Where-Object Name -ne 'profile'){
  $case,$round,$app=$folder.Name.Split('-');$base=$folder.FullName
  if((Get-Content "$base/job.tsv").Split("`t")[1] -ne '0'){throw "Unclosed job $base"}
  $common=[ordered]@{batch=$batch;case=$case;round=[int]$round;app=$app}
  if($batch -eq 'memory'){
   foreach($a in Read-TrialLines "$base/result.csv" 3){[pscustomobject]($common+@{private_bytes=[long]$a[0];working_bytes=[long]$a[1];commit_bytes=[long]$a[2]})}
  }elseif($batch -eq 'paired'){
   foreach($a in Read-TrialLines "$base/result.csv" 20){
    $valid=$true
    foreach($endpoint in 'wheel','end'){
     $image=[Drawing.Bitmap]::new("$base/$endpoint.png")
     $count=0
     foreach($i in 0..17){$n=0;foreach($x in 404..422){foreach($j in 171,174,177,180,183){if($image.GetPixel($x,$j+28*$i).R -gt 105){$n++}}};if($n -ge 6){$count++}}
     $image.Dispose();if($count -lt 16){$valid=$false}
    }
    [pscustomobject]($common+@{visible_ms=[int]$a[2];previous_ms=[int]$a[3];names_ms=[int]$a[4];full_ms=[int]$a[5];captures=[int]$a[6];private_bytes=[long]$a[11];working_bytes=[long]$a[12];commit_bytes=[long]$a[13];wheel_ms=[int]$a[14];cpu_ms=[double]$a[15];span_ms=[int]$a[16];idle_cpu_ms=[double]$a[17];after_bytes=[long]$a[18];after_commit_bytes=[long]$a[19];valid_scroll=$valid})
   }
  }elseif($case -eq 'Tree'){
   foreach($a in Read-TrialLines "$base/timings.csv" 5){if([int]$a[4] -ne 10 -or [int]$a[2] -lt 1){throw 'Search incomplete'};[pscustomobject]($common+@{first_ms=[int]$a[0];previous_ms=[int]$a[1];full_ms=[int]$a[2];captures=[int]$a[3];matches=[int]$a[4]})}
  }elseif($case -eq 'Visit'){
   foreach($a in Read-TrialLines "$base/visits.csv" 5){if([int]$a[2] -lt 1 -or $a[4] -notlike 'Large - *'){throw 'Unexpected folder'}; [pscustomobject]($common+@{step=[int]$a[0];names_ms=[int]$a[1];full_ms=[int]$a[2];captures=[int]$a[3]})}
  }elseif($case -eq 'Photos'){
   foreach($a in Import-Csv "$base/photos.csv"){
    if([int]$a.first_id -ne (13+18*[int]$a.step) -or [int]$a.all_ms -le 0){throw 'Wrong photo offset'}
    $bmp=[Drawing.Bitmap]::new("$base/first$($a.step).png");$blank=0;$other=0;$preview=0
    foreach($r in 0..3){foreach($c in 0..5){
     $scale=$bmp.Height/700
     $x=(423+113*$c)*$scale;$y=(163+(116+$scale)*$r)*$scale;$col=$bmp.GetPixel($x,$y)
     $id=[int]$a.first_id+$c+6*$r
     if([Math]::Abs($col.R-(195+$id*7%60)) -lt 3 -and [Math]::Abs($col.G-(25+$id*11%70)) -lt 3 -and [Math]::Abs($col.B-(80+$id*5%70)) -lt 3){$preview++;continue}
     $v=0;foreach($i in 0..6){foreach($j in 0..3){$col=$bmp.GetPixel($x+$i*9*$scale,$y+$j*5*$scale);if($col.R -gt 135 -or $col.B -gt 135){$v++}}}
     if($v -eq 0){$blank++}else{$other++}
    }}
    $bmp.Dispose();if($preview -ne [int]$a.first_count){throw 'Photo counter mismatch'}
    [pscustomobject]($common+@{step=[int]$a.step;first_ms=[int]$a.first_change_ms;full_ms=[int]$a.all_ms;first_count=[int]$a.first_count;photo_id=[int]$a.first_id;blank=$blank;other=$other})
   }
  }else{
   $steps = @(Import-Csv -LiteralPath "$base/steps.csv")
   if ($steps.Count -ne 36) { throw "Incomplete wheel trial $base" }
   foreach ($a in $steps) {
    if ([int]$a.first_ms -lt 0) { throw "Wheel timeout in $base" }
    $sample = $common + [ordered]@{
     step = [int]$a.step
     first_ms = [int]$a.first_ms
     captures = [int]$a.captures
     icons_first = [int]$a.icons_first
     icons_final = [int]$a.icons_final
     private_bytes = [long]$a.private_bytes
     commit_bytes = [long]$a.commit_bytes
     # Older trials measured elapsed time only.
     first_capture_us = $null
     settled_capture_us = $null
    }
    if ($a.PSObject.Properties['first_capture_us']) {
     if (!$a.first_capture_us -or !$a.settled_capture_us) { throw "Missing capture timing in $base" }
     $sample.first_capture_us = [long]$a.first_capture_us
     $sample.settled_capture_us = [long]$a.settled_capture_us
    }
    [pscustomobject]$sample
   }
  }
 }
}
$invalid=@($records | Where-Object {$_.batch -eq 'paired' -and !$_.valid_scroll} | ForEach-Object {"$($_.case)-$($_.round)"})
foreach($row in $records | Where-Object batch -eq paired){$row|Add-Member -NotePropertyName paired_scroll -NotePropertyValue ("$($row.case)-$($row.round)" -notin $invalid)}
$records|ConvertTo-Json -Depth 4 -Compress|Set-Content "$Output/trials.json" -Encoding utf8NoBOM
foreach($group in ($records | Group-Object batch,case)){
 $group.Group | Sort-Object round,app,step | Export-Csv "$Output/$($group.Name.Replace(', ','-')).csv" -UseQuotes AsNeeded
 "$($group.Name) $($group.Count)"
}
"Unmatched scroll pairs: $invalid"
# Only the benchmark item pane may leave the private captures. Exclude personal pins and other chrome.
foreach($app in 'RSExplorer','Explorer'){
 foreach($spec in @(@('photos/Photos-1-','first2','grid',467),@('photos/Photos-1-','step2','full',467),@('nameonly/Tree-2-','found','matches',487))){
  $src=Join-Path $Results ($spec[0]+$app+'/'+$spec[1]+'.png');$b=[Drawing.Bitmap]::new((Resolve-Path $src).Path)
  $tile=$b.Clone([Drawing.Rectangle]::new(395,137,680,$spec[3]),$b.PixelFormat)
  $tile.Save((Join-Path ([IO.Path]::GetFullPath($Output)) ($app+'-'+$spec[2]+'.png')),[Drawing.Imaging.ImageFormat]::Png);$b.Dispose();$tile.Dispose()
 }
}
if(Test-Path "$PSScriptRoot/report.template.html"){
 $template=Get-Content "$PSScriptRoot/report.template.html" -Raw
 $template.Replace('/*TRIALS*/',($records | ConvertTo-Json -Depth 4 -Compress))| Set-Content "$Output/report.html" -Encoding utf8NoBOM
}
