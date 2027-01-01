#requires -Version 7.0
<#
.SYNOPSIS
Installs, updates and uninstalls RSExplorer for real, on one of GitHub's throwaway machines.
.DESCRIPTION
Runs target/package/RSExplorer-setup.exe, silently and page by page, and looks at what is there afterwards: files,
shortcut, registration, service, running program, and at the end that nothing is left. It makes an older setup from the
same files to update from.

Most of it runs without an administrator's rights, as for most people (runner.cs). Nobody can answer Windows' question
about the search service there, so Windows is told to refuse by itself. A second round with an administrator's rights,
where Windows does not ask, stands for a yes. What no test here sees is the question itself.

It installs a service and changes the default file manager, so it refuses to run anywhere else.
#>
[CmdletBinding()]
param([string] $Pictures)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    throw 'This test changes the computer it runs on. It runs on the machines of GitHub Actions only.'
}

$root = (Resolve-Path -LiteralPath "$PSScriptRoot/../..").Path
$package = Join-Path $root 'target/package'
if (!$Pictures) { $Pictures = Join-Path $package 'pictures' }
[void][IO.Directory]::CreateDirectory($Pictures)
$setup = Join-Path $package 'RSExplorer-setup.exe'
$work = Join-Path $env:LOCALAPPDATA 'Temp\rsexplorer-setup-test'
[void][IO.Directory]::CreateDirectory($work)

$app = Join-Path $env:LOCALAPPDATA 'Programs\RSExplorer'
$program = Join-Path $app 'RSExplorer.exe'
$settings = Join-Path $env:LOCALAPPDATA 'RSExplorer'
$shortcut = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\RSExplorer.lnk'
$service = Join-Path $env:ProgramFiles 'RSExplorer search index\rsexplorer-index.exe'
$index = Join-Path $env:SystemRoot 'System32\config\systemprofile\AppData\Local\RSExplorer search index'
$uninstall = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\RSExplorer_is1'
$registration = 'HKCU:\Software\RSExplorer\DefaultManagerV1'
$run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
$only = 'README.txt', 'SHA256SUMS.txt'

Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing.Common
Add-Type -Path "$PSScriptRoot/runner.cs" -ReferencedAssemblies @(
    'System.Drawing.Common', 'System.Drawing.Primitives', 'System.Private.Windows.Core', 'System.Private.Windows.GdiPlus',
    'System.Collections', 'System.Runtime.InteropServices', 'System.Security.Principal.Windows', 'System.Security.Claims',
    'System.Threading.Thread', 'Microsoft.Win32.Primitives')

$failed = [Collections.Generic.List[string]]::new()
function Check([string] $What, $Good, $Found = '') {
    if ($Good) { Write-Host "    ok      $What" } else { Write-Host "    FAILED  $What  $Found"; $failed.Add("$part`: $What  $Found") }
}

# One part goes on after another's failure, so that a run says as much as it can.
function Part([string] $Name, [scriptblock] $Body) {
    $script:part = $Name
    Write-Host "::group::$Name"
    try { . $Body } catch {
        Check "went to its end" $false "$_ ($($_.InvocationInfo.ScriptLineNumber))"
        [Screen]::Windows() | ForEach-Object { Write-Host "    window $($_.Process) [$($_.Class)] $($_.Title)" }
        # What hangs would make every part after it fail as well.
        Get-Process RSExplorer, RSExplorer-setup*, unins000, _unins* -ErrorAction Ignore | Stop-Process -Force
        Start-Sleep 1
    }
    Write-Host '::endgroup::'
}

function Wait-For([string] $What, [scriptblock] $Test, [int] $Seconds = 20) {
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do { $found = & $Test; if ($found) { return $found }; Start-Sleep -Milliseconds 200 } while ($clock.Elapsed.TotalSeconds -lt $Seconds)
    throw "Waited $Seconds s for $What."
}

# --- What is there

function Get-Hash([string] $Path) { if (Test-Path -LiteralPath $Path) { (Get-FileHash -LiteralPath $Path).Hash } }
function Get-Version([string] $Path) { $i = [Diagnostics.FileVersionInfo]::GetVersionInfo($Path); "$($i.FileMajorPart).$($i.FileMinorPart).$($i.FileBuildPart)" }
function Get-Program { Get-Process RSExplorer -ErrorAction Ignore | Where-Object Path -eq $program }
function Get-Browser { [Screen]::Windows() | Where-Object Class -eq 'GpuiFast::Window' }
function Get-Text([string] $Name, [string] $Message) {
    # The words of a page, from the translation that Inno Setup brings. The Windows 11 style shows "Next >" without the arrow.
    $file = $Name -eq 'en' ? 'Default.isl' : "Languages/$(@{ zh_CN = 'ChineseSimplified'; zh_TW = 'ChineseTraditional'; ja = 'Japanese'; ko = 'Korean' }[$Name]).isl"
    [regex]::Match((Get-Content -LiteralPath (Join-Path $inno $file) -Raw), "(?m)^$Message=(.*?)( >)?\r?$").Groups[1].Value
}

function Get-Registry([string] $Path) {
    if (!(Test-Path -LiteralPath $Path)) { return }
    foreach ($key in @(Get-Item -LiteralPath $Path) + @(Get-ChildItem -LiteralPath $Path -Recurse)) {
        "$key"
        foreach ($name in $key.GetValueNames()) { "$key [$name] $($key.GetValueKind($name)) $($key.GetValue($name, $null, 'DoNotExpandEnvironmentNames'))" }
    }
}

# Everything that RSExplorer, its setup and its service could leave behind.
function Get-State {
    'Folder', 'Directory', 'Drive', 'CLSID\{52205fd8-5dfb-447d-801a-d0b52f2e83e1}' | ForEach-Object { Get-Registry "HKCU:\Software\Classes\$_" }
    Get-Registry $run
    Get-Registry 'HKCU:\Software\RSExplorer'
    (Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall', 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall' -ErrorAction Ignore).Name
    (Get-ChildItem "$env:APPDATA\Microsoft\Windows\Start Menu", "$env:ProgramData\Microsoft\Windows\Start Menu", "$HOME\Desktop", "$env:PUBLIC\Desktop" -Recurse -Force -ErrorAction Ignore).FullName
    foreach ($folder in $app, $settings, $index, (Split-Path $service)) { if (Test-Path -LiteralPath $folder) { $folder } }
    if (Test-Path 'HKLM:\SYSTEM\CurrentControlSet\Services\RSExplorerIndex') { 'the service' }
}

# What the program asks the service, over the same pipe.
function Send-Index([string] $Request) {
    $pipe = [IO.Pipes.NamedPipeClientStream]::new('.', 'ProtectedPrefix\Administrators\rsexplorer-index-v1', 'InOut', 'None', 'Identification')
    try {
        $pipe.Connect(15000)
        $bytes = [Text.Encoding]::UTF8.GetBytes($Request)
        $pipe.Write([BitConverter]::GetBytes([uint32]$bytes.Length)); $pipe.Write($bytes); $pipe.Flush()
        $head = [byte[]]::new(5); $pipe.ReadExactly($head, 0, 5)
        $answer = [byte[]]::new([BitConverter]::ToUInt32($head, 0) - 1); $pipe.ReadExactly($answer, 0, $answer.Length)
        [Text.Encoding]::UTF8.GetString($answer) | ConvertFrom-Json
    } finally { $pipe.Dispose() }
}
function Get-Index { (Send-Index '"status"').status }

function Test-Installed([string] $Files) {
    foreach ($file in Get-ChildItem -LiteralPath $Files -File -Recurse | Where-Object Name -notin $only) {
        $place = [IO.Path]::GetRelativePath($Files, $file.FullName)
        Check "$place is there" ((Get-Hash (Join-Path $app $place)) -eq (Get-Hash $file.FullName))
    }
    $expected = @(Get-ChildItem -LiteralPath $Files -File -Recurse | Where-Object Name -notin $only | ForEach-Object Name) + 'unins000.exe' + 'unins000.dat'
    $found = @(Get-ChildItem -LiteralPath $app -File -Recurse | ForEach-Object Name)
    Check 'nothing else is' (!(Compare-Object $expected $found)) "$found"
    $version = Get-Version "$Files/RSExplorer.exe"
    $entry = Get-ItemProperty -LiteralPath $uninstall
    Check 'the installed apps have its name' ($entry.DisplayName -ceq 'RSExplorer') $entry.DisplayName
    Check 'and version' ($entry.DisplayVersion -eq $version) $entry.DisplayVersion
    Check 'and publisher' ($entry.Publisher -ceq 'RSExplorer') $entry.Publisher
    Check 'and icon' ($entry.DisplayIcon -eq $program) $entry.DisplayIcon
    $size = (Get-ChildItem -LiteralPath $app -File -Recurse | Measure-Object Length -Sum).Sum / 1KB
    Check 'and size' ([Math]::Abs($entry.EstimatedSize - $size) -lt $size * 0.1) "$($entry.EstimatedSize) KB of $size"
    $target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
    Check 'the shortcut in the Start menu leads to it, letter by letter' ($target -ceq $program) $target
    Check 'there is no icon on the desktop' (!(Test-Path "$HOME\Desktop\RSExplorer.lnk") -and !(Test-Path "$env:PUBLIC\Desktop\RSExplorer.lnk"))
}

# --- What is done

$logs = 0
function Invoke-Setup([string] $File, [switch] $Administrator, [int] $Seconds = 150, [string] $More) {
    $script:logs++
    $script:log = Join-Path $work "setup-$logs.log"
    $arguments = "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=`"$log`" $More"
    if ($Administrator) {
        $process = Start-Process -FilePath $File -ArgumentList $arguments -PassThru
        if (!$process.WaitForExit($Seconds * 1000)) { throw "$File still runs after $Seconds s." }
        return $process.ExitCode
    }
    [Person]::Run("`"$File`" $arguments", $Seconds)
}
function Get-Log { Get-Content -LiteralPath $log | Where-Object { $_ -match 'RSExplorer\.exe |search service|newer version|Exception|Not started' } | ForEach-Object { Write-Host "    log     $_" } }

function Close-Browser {
    Get-Browser | ForEach-Object { [Screen]::Close($_.Handle) }
    [void](Wait-For 'the windows to close' { !(Get-Browser) })
}

# Clicks a control of RSExplorer by its name for screen readers.
function Invoke-Control([IntPtr] $Window, [string] $Name) {
    $automation = [Windows.Automation.AutomationElement]
    $spot = Wait-For "'$Name'" {
        $named = [Windows.Automation.PropertyCondition]::new($automation::NameProperty, $Name)
        foreach ($element in $automation::FromHandle($Window).FindAll('Descendants', $named)) {
            if ($element.Current.ControlType.ProgrammaticName -match 'Button|Switch|CheckBox' -and $element.Current.IsEnabled) {
                $box = $element.Current.BoundingRectangle
                if (!$box.IsEmpty) { return @{ x = [int]($box.X + $box.Width / 2); y = [int]($box.Y + $box.Height / 2) } }
            }
        }
    }
    [Screen]::Click($Window, $spot.x, $spot.y)
}

# The button with these words, in a window of setup or of the uninstaller.
function Find-Button([IntPtr] $Window, [string] $Words) {
    [Screen]::Inside($Window) | Where-Object { $_.Title.Replace('&', '') -eq $Words.Replace('&', '') -and $_.Class -match 'Button' } | Select-Object -First 1
}
function Wait-Dialog([string] $Processes, [string] $Words) {
    Wait-For "the window with '$Words'" {
        $running = @(Get-Process $Processes -ErrorAction Ignore | ForEach-Object Id)
        [Screen]::Windows() | Where-Object { $_.Process -in $running -and (Find-Button $_.Handle $Words) } | Select-Object -First 1
    } 60
}
function Invoke-Button([IntPtr] $Window, [string] $Words) { [Screen]::Press((Find-Button $Window $Words).Handle) }

# --- Two versions of the same files

$inno = Split-Path (& "$PSScriptRoot/Get-InnoSetup.ps1")
$current = Join-Path $work 'current'
[IO.Compression.ZipFile]::ExtractToDirectory((Join-Path $package 'RSExplorer-portable.zip'), $current)
$version = Get-Version "$current/RSExplorer.exe"
$older = Join-Path $work 'older'
Copy-Item -LiteralPath $current -Destination $older -Recurse
# RSExplorer.exe says 0.0.9 in its version resource, which is what setup compares.
$bytes = [IO.File]::ReadAllBytes("$older/RSExplorer.exe")
$at = [Text.Encoding]::Latin1.GetString($bytes).IndexOf("`u{BD}`u{04}`u{EF}`u{FE}", [StringComparison]::Ordinal)
foreach ($field in 8, 16) {
    [BitConverter]::GetBytes([uint32]0).CopyTo($bytes, $at + $field)
    [BitConverter]::GetBytes([uint32](9 -shl 16)).CopyTo($bytes, $at + $field + 4)
}
[IO.File]::WriteAllBytes("$older/RSExplorer.exe", $bytes)
# The service tells its version over the pipe. The compiler keeps the text in pieces of four letters.
$serviceVersion = [regex]::Match((Get-Content -LiteralPath "$root/rsexplorer-index/Cargo.toml" -Raw), '(?m)^version = "([^"]+)"').Groups[1].Value
$text = [Text.Encoding]::Latin1.GetString([IO.File]::ReadAllBytes("$older/rsexplorer-index.exe"))
[IO.File]::WriteAllBytes("$older/rsexplorer-index.exe", [Text.Encoding]::Latin1.GetBytes($text.Replace($serviceVersion.Substring(0, 4), '0.0.')))
& "$PSScriptRoot/New-RSExplorerSetup.ps1" -Files $older -Version 0.0.9 -Output (Join-Path $work 'older-setup') | Out-Null
$olderSetup = Join-Path $work 'older-setup/RSExplorer-setup.exe'

# --- The computer before

# Windows refuses by itself what somebody without an administrator's rights would be asked about.
Set-ItemProperty HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System ConsentPromptBehaviorUser 0
# As on a new account, where nothing starts at sign-in yet and Windows has not even made the key.
Remove-Item -LiteralPath $run -Recurse -ErrorAction Ignore
# Another file manager's choice, which has to come back.
$verb = New-Item 'HKCU:\Software\Classes\Directory\shell\open\command' -Force
Set-ItemProperty $verb.PSPath '(default)' '"%SystemRoot%\explorer.exe" "%1"' -Type ExpandString
$before = @(Get-State)
$user = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value

Part 'A first installation needs no administrator approval and leaves Fast search off' {
    Check 'the exit code is 0' (($code = Invoke-Setup $olderSetup) -eq 0) $code
    Get-Log
    Test-Installed $older
    Check 'setup does nothing about the service' ((Get-Content $log -Raw) -notmatch '-service')
    Check 'there is no service' (!(Get-Service RSExplorerIndex -ErrorAction Ignore))
    Check 'RSExplorer is not the default file manager' (!(Test-Path $registration))
    Check 'and does not run' (!(Get-Program))
}

Part 'RSExplorer starts and becomes the default file manager' {
    [void][Person]::Start("`"$program`"")
    $window = Wait-For 'the window' { Get-Browser | Select-Object -First 1 }
    Start-Sleep 2
    [Screen]::Picture($window.Handle, "$Pictures/rsexplorer-welcome.png")
    # The runner automatically declines elevation. Only an explicit click should attempt installation.
    Invoke-Control $window.Handle 'Turn on the service'
    Start-Sleep 1
    Check 'declining Fast search leaves the service absent' (!(Get-Service RSExplorerIndex -ErrorAction Ignore))
    Invoke-Control $window.Handle 'Default file manager'
    $dialog = Wait-For 'its question' { [Screen]::Windows() | Where-Object { $_.Class -eq '#32770' -and $_.Process -eq $window.Process } | Select-Object -First 1 }
    [Screen]::Answer($dialog.Handle, 6)
    [void](Wait-For 'the registration' { Test-Path $registration })
    $registered = (Get-ItemProperty $registration).Application
    Check 'it is registered under the path of the shortcut' ($registered -ceq $program) $registered
    Check 'and starts at sign-in' ((Get-ItemProperty $run).RSExplorer -ceq "`"$program`" --default-file-manager")
    Invoke-Control $window.Handle 'Start browsing'
    Start-Sleep 3
    [Screen]::Picture($window.Handle, "$Pictures/rsexplorer.png")
    Close-Browser
    Start-Sleep 2
    Check 'it waits without a window' (@(Get-Program).Count -eq 1) @(Get-Program).Count
}
$registered = @(Get-Registry $registration)

Part 'A copy that has not ended is not cut off' {
    foreach ($folder in 'from', 'to') { [void][IO.Directory]::CreateDirectory("$work/$folder"); Set-Content "$work/$folder/held.txt" $folder }
    # Windows asks what to do about the file that is there already, and the copy waits for the answer.
    [void][Person]::Start("`"$program`" --select `"$work\from\held.txt`"")
    $from = Wait-For 'the first folder' { Get-Browser | Where-Object Title -like 'from*' }
    Start-Sleep 2
    Invoke-Control $from.Handle 'Copy'
    [void][Person]::Start("`"$program`" --shell-open `"$work\to`"")
    $to = Wait-For 'the second folder' { Get-Browser | Where-Object Title -like 'to*' }
    Start-Sleep 2
    Invoke-Control $to.Handle 'Paste'
    $question = Wait-For 'the question' { [Screen]::Windows() | Where-Object { $_.Process -eq $to.Process -and $_.Class -eq 'OperationStatusWindow' } | Select-Object -First 1 }
    Start-Sleep 1
    [Screen]::Picture($question.Handle, "$Pictures/copy-waits.png")

    Check 'setup gives up with exit code 7' (($code = Invoke-Setup $setup) -eq 7) $code
    Get-Log
    Check 'the program was not replaced' ((Get-Hash $program) -eq (Get-Hash "$older/RSExplorer.exe"))
    Check 'the question is still there' ([Screen]::Windows() | Where-Object Handle -eq $question.Handle)
    Check 'and everything stays registered' (!(Compare-Object $registered @(Get-Registry $registration)))

    # "Replace the file in the destination"
    $id = [Windows.Automation.PropertyCondition]::new([Windows.Automation.AutomationElement]::AutomationIdProperty, 'IdTileKeepSource')
    $replace = Wait-For 'the answer' { [Windows.Automation.AutomationElement]::FromHandle($question.Handle).FindFirst('Descendants', $id) }
    $replace.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
    [void](Wait-For 'the copy' { (Get-Content "$work/to/held.txt") -eq 'from' })
    Check 'the copy went to its end' $true
    [void](Wait-For 'the end of the program' { !(Get-Program) })
    Check 'and then RSExplorer ended by itself' $true
}

Part 'An update while RSExplorer is open' {
    [void][Person]::Start("`"$program`"")
    $window = Wait-For 'the window' { Get-Browser | Select-Object -First 1 }
    Start-Sleep 2
    Check 'an automatic update gives up with exit code 7' (($code = Invoke-Setup $setup -More '/IDLE') -eq 7) $code
    Check 'and leaves the window open' (Get-Browser | Where-Object Handle -eq $window.Handle)
    Check 'the exit code is 0' (($code = Invoke-Setup $setup) -eq 0) $code
    Get-Log
    Test-Installed $current
    $again = Wait-For 'a new window' { Get-Browser | Where-Object Process -ne $window.Process | Select-Object -First 1 }
    Check 'it is open again, as the new version' ((Get-Version (Get-Process -Id $again.Process).Path) -eq $version)
    Check 'its settings are the same' ((Get-ChildItem $settings -File | Get-Content -Raw -ErrorAction Ignore) -match 'welcome_complete=true')
    Check 'it is still registered' (!(Compare-Object $registered @(Get-Registry $registration)))
    Check 'there is still no service' (!(Get-Service RSExplorerIndex -ErrorAction Ignore))
    Close-Browser
}

Part 'An update while RSExplorer only waits' {
    Start-Sleep 2
    $waiting = Get-Program
    Check 'it waits without a window' (@($waiting).Count -eq 1 -and !(Get-Browser)) @($waiting).Count
    Check 'the exit code is 0' (($code = Invoke-Setup $setup -More '/IDLE') -eq 0) $code
    Get-Log
    Start-Sleep 2
    $now = Get-Program
    Check 'another process waits now' (@($now).Count -eq 1 -and $now.Id -ne $waiting.Id -and !(Get-Browser)) "$($waiting.Id), $($now.Id)"
    # Windows opens a folder with the default file manager.
    [void][Person]::Start("`"$env:SystemRoot\System32\cmd.exe`" /d /c start `"`" `"$work\to`"")
    $window = Wait-For 'the folder' { Get-Browser | Where-Object Title -like 'to*' }
    Check 'and answers when a folder is opened' ($window.Process -eq $now.Id)
    Close-Browser
}

Part 'An older version is refused' {
    $running = (Get-Program).Id
    Check 'the exit code is 1' (($code = Invoke-Setup $olderSetup) -eq 1) $code
    Get-Log
    Test-Installed $current
    Check 'RSExplorer was left running' ((Get-Program).Id -eq $running)
}

Part 'The pages' {
    $theme = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize'
    foreach ($language in 'zh_CN', 'zh_TW', 'ja', 'ko', 'en') {
        foreach ($dark in $language -eq 'en' ? @(1, 0) : @(0)) {
            Set-ItemProperty $theme AppsUseLightTheme (1 - $dark)
            $name = $dark ? "$language-dark" : $language
            Get-Browser | ForEach-Object { [Screen]::Close($_.Handle) }
            [void][Person]::Start("`"$setup`" /LANG=$language")
            $page = 0
            foreach ($button in 'ButtonNext', 'ButtonInstall', 'ButtonFinish') {
                $words = Get-Text $language $button
                $wizard = Wait-Dialog 'RSExplorer-setup*' $words
                Start-Sleep 1
                $page++
                [Screen]::Picture($wizard.Handle, "$Pictures/setup-$name-$page.png")
                Invoke-Button $wizard.Handle $words
            }
            $window = Wait-For 'RSExplorer, started from the last page' { Get-Browser | Where-Object { !(Get-Process -Id $_.Process).HasExited } | Select-Object -First 1 }
            Check "$name goes through and starts RSExplorer" ($window)
            [void](Wait-For 'the end of setup' { !(Get-Process RSExplorer-setup* -ErrorAction Ignore) })
        }
    }
    [void][Person]::Start("`"$olderSetup`" /LANG=en")
    $refusal = Wait-Dialog 'RSExplorer-setup*' 'OK'
    Start-Sleep 1
    [Screen]::Picture($refusal.Handle, "$Pictures/setup-older.png")
    Invoke-Button $refusal.Handle 'OK'
}

Part 'A newer service is refused' {
    & "$older/rsexplorer-index.exe" install --allow-sid $user
    Check 'an older service is there' ((Get-Index).version -like '0.0.*') (Get-Index).version
    Check 'setup still ends with 0' (($code = Invoke-Setup $setup) -eq 0) $code
    Get-Log
    Check 'setup asked for the update' ((Get-Content $log -Raw) -match '--update-service: \d+')
    Check 'and the older service goes on' ((Get-Service RSExplorerIndex).Status -eq 'Running' -and (Get-Hash $service) -eq (Get-Hash "$older/rsexplorer-index.exe"))
}

Part 'Uninstalling page by page, with the service refused' {
    $entry = (Get-ItemProperty $uninstall).UninstallString
    [void][Person]::Start($entry)
    $shown = 0
    foreach ($words in 'Yes', 'Keep settings', 'OK', 'OK') {
        $window = Wait-Dialog '_unins*' $words
        Start-Sleep 1
        $shown++
        [Screen]::Picture($window.Handle, "$Pictures/uninstall-$shown.png")
        Invoke-Button $window.Handle $words
        [void](Wait-For 'the next window' { ![Screen]::Windows().Where({ $_.Handle -eq $window.Handle }) })
    }
    [void](Wait-For 'the end of the uninstaller' { !(Get-Process _unins*, unins000 -ErrorAction Ignore) })
    Check 'the files are gone' (!(Test-Path $app)) (Get-ChildItem $app -Recurse -ErrorAction Ignore)
    Check 'RSExplorer does not run' (!(Get-Program))
    Check 'the service is still there, as the last window says' ((Get-Service RSExplorerIndex).Status -eq 'Running')
    Check 'the settings were kept' (Test-Path $settings)
    $left = @(Get-State | Where-Object { $_ -notin $settings, $index, (Split-Path $service), 'the service' })
    Check 'the previous file manager is back, and nothing else is left' (!(Compare-Object $before $left)) (Compare-Object $before $left | Out-String)
}

Part 'Setup takes over a copy that was unpacked by hand' {
    Copy-Item -LiteralPath $older -Destination $app -Recurse
    [void][Person]::Start("`"$program`" `"$work\to`"")
    $window = Wait-For 'the window' { Get-Browser | Select-Object -First 1 }
    Check 'the exit code is 0' (($code = Invoke-Setup $setup) -eq 0) $code
    Get-Log
    Test-Installed $current
    [void](Wait-For 'RSExplorer again' { Get-Browser | Where-Object Process -ne $window.Process })
    Check 'it is open again' $true
}

# From here on with an administrator's rights, where Windows does not ask. Inno Setup's uninstaller then wants them too.
Part 'The newer service is approved' {
    Check 'the exit code is 0' (($code = Invoke-Setup $setup -Administrator) -eq 0) $code
    Get-Log
    Check 'the new service runs' ((Get-Service RSExplorerIndex).Status -eq 'Running' -and (Get-Hash $service) -eq (Get-Hash "$current/rsexplorer-index.exe"))
    Check 'it says its version' ((Get-Index).version -eq $serviceVersion) (Get-Index).version
    $drive = Wait-For 'the index of a drive' { (Get-Index).drives | Where-Object { $_.state -eq 'ready' -and $_.files -gt 0 } | Select-Object -First 1 } 180
    Check 'and has read a drive' $true
    Write-Host "    drive $($drive.drive): $($drive.files) files"
    [void](Send-Index '{"switch":false}')
    [void](Wait-For 'the end of the index' { !(Get-Index).drives })
    Check 'switched off, it keeps no index' $true
    Restart-Service RSExplorerIndex
    Check 'nor when it starts again' (!(Get-Index).drives)
    [void](Send-Index '{"switch":true}')
    [void](Wait-For 'the index again' { (Get-Index).drives | Where-Object { $_.state -eq 'ready' -and $_.files -gt 0 } } 180)
    Check 'and switched on, it has one again' $true
    Check 'RSExplorer was not started with an administrator''s rights' (!(Get-Program))
    $process = (Get-CimInstance Win32_Service -Filter "Name='RSExplorerIndex'").ProcessId
    Check 'the same version again ends with 0' (($code = Invoke-Setup $setup) -eq 0) $code
    Check 'Windows was not asked' ((Get-Content $log -Raw) -match '--update-service: 0')
    Check 'and leaves the service alone' ((Get-CimInstance Win32_Service -Filter "Name='RSExplorerIndex'").ProcessId -eq $process)
}

Part 'Uninstalling everything, silently' {
    $entry = (Get-ItemProperty $uninstall).QuietUninstallString
    Check 'Windows has a command for it' ($entry -match '^"([^"]+)" /SILENT$') $entry
    $log = Join-Path $work 'uninstall.log'
    $process = Start-Process -FilePath "$app\unins000.exe" -ArgumentList "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DELETESETTINGS /LOG=`"$log`"" -PassThru
    Check 'it ends' ($process.WaitForExit(120000))
    Check 'the exit code is 0' ($process.ExitCode -eq 0) $process.ExitCode
    [void](Wait-For 'the end of the uninstaller' { !(Get-Process _unins*, unins000 -ErrorAction Ignore) })
    Get-Log
    Check 'there is no service' (!(Get-Service RSExplorerIndex -ErrorAction Ignore))
    Check 'nothing is left behind' (!(Compare-Object $before @(Get-State))) (Compare-Object $before @(Get-State) | Out-String)
}

Part 'For all users' {
    $everyone = Join-Path $env:ProgramFiles 'RSExplorer'
    Check 'the exit code is 0' (($code = Invoke-Setup $setup -Administrator -More '/ALLUSERS') -eq 0) $code
    Get-Log
    Check 'it is in Program Files' ((Get-Hash "$everyone\RSExplorer.exe") -eq (Get-Hash "$current/RSExplorer.exe"))
    Check 'and not in the folder of the user' (!(Test-Path $app))
    Check 'the installed apps of all users have it' (Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\RSExplorer_is1')
    Check 'and so has their Start menu' (Test-Path "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\RSExplorer.lnk")
    Check 'the same setup again keeps to it' (($code = Invoke-Setup $setup -Administrator -More '/ALLUSERS') -eq 0 -and !(Test-Path $app)) $code
    $process = Start-Process -FilePath "$everyone\unins000.exe" -ArgumentList '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /DELETESETTINGS' -PassThru
    Check 'it is uninstalled' ($process.WaitForExit(120000) -and $process.ExitCode -eq 0)
    [void](Wait-For 'the end of the uninstaller' { !(Get-Process _unins*, unins000 -ErrorAction Ignore) })
    Check 'nothing is left behind' (!(Test-Path $everyone) -and !(Compare-Object $before @(Get-State))) (Compare-Object $before @(Get-State) | Out-String)
}

Copy-Item "$work/*.log" $Pictures
$summary = $failed.Count ? "### The setup failed $($failed.Count) checks" : '### The setup was installed, updated and uninstalled'
if ($env:GITHUB_STEP_SUMMARY) { @($summary) + @($failed | ForEach-Object { "- $_" }) >> $env:GITHUB_STEP_SUMMARY }
if ($failed.Count) {
    Write-Host "$($failed.Count) checks failed:"
    $failed | ForEach-Object { Write-Host "  $_" }
    exit 1
}
