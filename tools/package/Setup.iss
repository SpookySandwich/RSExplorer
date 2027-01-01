; RSExplorer-setup.exe, for Inno Setup. New-RSExplorerSetup.ps1 compiles it and passes
;   Files    the unpacked portable ZIP, so that both downloads hold the same files
;   Version  the version in Cargo.toml
;
; What this file does not know is in src/setup.rs: how RSExplorer is closed, when its search service is out of date and
; how the previous file manager comes back. It only runs RSExplorer.exe for that and reads the exit code.

#define Name "RSExplorer"
#define Repository "https://github.com/SpookySandwich/RSExplorer"
#define Icon "..\..\docs\images\icon.png"

[Setup]
AppId={#Name}
AppName={#Name}
AppVersion={#Version}
AppPublisher={#Name}
AppPublisherURL={#Repository}
AppSupportURL={#Repository}/issues
AppUpdatesURL={#Repository}/releases
VersionInfoVersion={#Version}
OutputBaseFilename={#Name}-setup
SetupIconFile=..\..\assets\rsexplorer.ico
UninstallDisplayName={#Name}
UninstallDisplayIcon={app}\{#Name}.exe

; For the current user, in %LOCALAPPDATA%\Programs, without an administrator's rights.
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#Name}
DisableDirPage=yes
DisableProgramGroupPage=yes
; Windows 11 on an x64 PC.
MinVersion=10.0.22000
SetupArchitecture=x64
ArchitecturesAllowed=x64os

; RSExplorer is closed by its own means, which wait for a copy. Windows' would end it.
CloseApplications=no
RestartApplications=no
SetupMutex={#Name}Setup
; What setup starts would inherit this, and a file manager has to follow the links that its user made.
RedirectionGuard=no

Compression=lzma2/max
SolidCompression=yes

WizardStyle=modern dynamic windows11
WizardSizePercent=100
WizardSmallImageFile={#Icon}
WizardSmallImageFileDynamicDark={#Icon}
WizardImageFile={#Icon}
WizardImageFileDynamicDark={#Icon}
ShowLanguageDialog=no
UsePreviousLanguage=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "zh_CN"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
Name: "zh_TW"; MessagesFile: "compiler:Languages\ChineseTraditional.isl"
Name: "ja"; MessagesFile: "compiler:Languages\Japanese.isl"
Name: "ko"; MessagesFile: "compiler:Languages\Korean.isl"

[Files]
; First, so that nothing else has been replaced yet if this one can't be.
Source: "{#Files}\RSExplorer.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Files}\rsexplorer-index.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Files}\LICENSE.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Files}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Dirs]
; Also when they were there before, as after unpacking the ZIP by hand.
Name: "{app}"; Flags: uninsalwaysuninstall
Name: "{app}\licenses"; Flags: uninsalwaysuninstall

[InstallDelete]
; What only the ZIP has, if it was unpacked here.
Type: files; Name: "{app}\README.txt"; Check: UnpackedByHand
Type: files; Name: "{app}\SHA256SUMS.txt"; Check: UnpackedByHand

[Icons]
Name: "{autoprograms}\{#Name}"; Filename: "{code:ProgramFile}"

[Registry]
; Making RSExplorer the default file manager leaves this key behind when it is undone.
Root: HKCU; Subkey: "Software\{#Name}"; Flags: dontcreatekey uninsdeletekeyifempty

[Run]
Filename: "{code:ProgramFile}"; Description: "{cm:StartProgram}"; \
  Flags: postinstall nowait skipifsilent; Check: not IsAdmin

[Messages]
en.FinishedHeadingLabel=RSExplorer is installed
en.FinishedLabel=You will find RSExplorer in the Start menu. To uninstall it, open Settings > Apps > Installed apps.
en.ConfirmUninstall=Do you want to uninstall %1?
zh_CN.FinishedHeadingLabel=RSExplorer 已安装
zh_CN.FinishedLabel=可以从“开始”菜单打开 RSExplorer。如需卸载，请打开“设置”>“应用”>“安装的应用”。
zh_CN.ConfirmUninstall=是否卸载 %1？
zh_TW.FinishedHeadingLabel=RSExplorer 已安裝
zh_TW.FinishedLabel=您可以從 [開始] 功能表開啟 RSExplorer。若要解除安裝，請開啟 [設定] > [應用程式] > [已安裝的應用程式]。
zh_TW.ConfirmUninstall=要解除安裝 %1 嗎？
ja.FinishedHeadingLabel=RSExplorer をインストールしました
ja.FinishedLabel=RSExplorer はスタート メニューから開けます。アンインストールするには、[設定] > [アプリ] > [インストールされているアプリ] を開いてください。
ja.ConfirmUninstall=%1 をアンインストールしますか？
ko.FinishedHeadingLabel=RSExplorer를 설치했습니다
ko.FinishedLabel=시작 메뉴에서 RSExplorer를 열 수 있습니다. 제거하려면 [설정] > [앱] > [설치된 앱]을 여세요.
ko.ConfirmUninstall=%1을(를) 제거하시겠습니까?

[CustomMessages]
en.New=RSExplorer is installed for your Windows account only. No administrator approval is needed.%n%nFast search is optional. You can turn it on in RSExplorer Settings.
zh_CN.New=仅为你的 Windows 帐户安装 RSExplorer，无需管理员权限。%n%n快速搜索是可选功能，可以在“RSExplorer 设置”中开启。
zh_TW.New=只為您的 Windows 帳戶安裝 RSExplorer，不需要系統管理員權限。%n%n快速搜尋是選用功能，您可以在 [RSExplorer 設定] 中開啟。
ja.New=RSExplorer はお使いの Windows アカウントにのみインストールされます。管理者の承認は不要です。%n%n高速検索は RSExplorer の設定で必要に応じて有効にできます。
ko.New=RSExplorer는 현재 Windows 계정에만 설치됩니다. 관리자 승인이 필요하지 않습니다.%n%n빠른 검색은 선택 사항이며 RSExplorer 설정에서 켤 수 있습니다.

en.Again=Setup will close RSExplorer if it’s running and install version %1. Your settings will stay the same.%n%nIf you use Fast search, Windows may ask you to approve an update to the search service.
zh_CN.Again=安装程序将关闭正在运行的 RSExplorer 并安装 %1 版，保留你的设置。%n%n如果已开启快速搜索，Windows 可能会请求批准更新搜索服务。
zh_TW.Again=安裝程式會關閉執行中的 RSExplorer 並安裝 %1 版。您的設定將會保留。%n%n如果您已開啟快速搜尋，Windows 可能會要求您核准更新搜尋服務。
ja.Again=実行中の RSExplorer を閉じてバージョン %1 をインストールします。現在の設定は保持されます。%n%n高速検索を有効にしている場合、検索サービスの更新に Windows の承認が必要になることがあります。
ko.Again=실행 중인 RSExplorer를 닫고 버전 %1을(를) 설치합니다. 현재 설정은 유지됩니다.%n%n빠른 검색을 사용 중이면 Windows에서 검색 서비스 업데이트 승인을 요청할 수 있습니다.

en.UpdatingService=Checking for a Fast search update...
zh_CN.UpdatingService=正在检查快速搜索更新...
zh_TW.UpdatingService=正在檢查快速搜尋更新...
ja.UpdatingService=高速検索の更新を確認しています...
ko.UpdatingService=빠른 검색 업데이트를 확인하는 중...

en.StartProgram=Start RSExplorer
zh_CN.StartProgram=启动 RSExplorer
zh_TW.StartProgram=啟動 RSExplorer
ja.StartProgram=RSExplorer を起動する
ko.StartProgram=RSExplorer 시작

en.Newer=RSExplorer %1 is installed already. This is version %2, and Setup doesn't replace a newer version with an older one.%n%nTo go back to the older one, uninstall RSExplorer first.
zh_CN.Newer=已安装 RSExplorer %1，而这个安装程序的版本是 %2。安装程序不会用旧版本替换新版本。%n%n如果要换回旧版本，请先卸载 RSExplorer。
zh_TW.Newer=已安裝 RSExplorer %1，而這個安裝程式的版本是 %2。安裝程式不會以較舊的版本取代較新的版本。%n%n若要換回較舊的版本，請先解除安裝 RSExplorer。
ja.Newer=RSExplorer %1 が既にインストールされています。このセットアップのバージョンは %2 です。新しいバージョンを古いバージョンに置き換えることはできません。%n%n古いバージョンに戻すには、先に RSExplorer をアンインストールしてください。
ko.Newer=RSExplorer %1이(가) 이미 설치되어 있습니다. 이 설치 프로그램의 버전은 %2이며, 새 버전을 이전 버전으로 바꾸지 않습니다.%n%n이전 버전으로 돌아가려면 먼저 RSExplorer를 제거하세요.

en.Busy=RSExplorer is still busy
zh_CN.Busy=RSExplorer 仍有操作未完成
zh_TW.Busy=RSExplorer 仍有作業未完成
ja.Busy=RSExplorer の処理が終わっていません
ko.Busy=RSExplorer의 작업이 아직 끝나지 않았습니다
en.BusyText=It is still copying files, or one of its dialogs is open, and that is never cut off. Wait until the copy is done, or close the dialog, and then try again.
zh_CN.BusyText=RSExplorer 还在复制文件，或者有对话框没有关闭，这些操作不会被中断。请等复制完成或关闭对话框，然后重试。
zh_TW.BusyText=RSExplorer 還在複製檔案，或有對話方塊尚未關閉，這些作業不會被中斷。請等複製完成或關閉對話方塊，然後再試一次。
ja.BusyText=ファイルをコピーしているか、ダイアログが開いたままです。これらの処理が中断されることはありません。コピーが終わるのを待つか、ダイアログを閉じてから、もう一度お試しください。
ko.BusyText=파일을 복사하고 있거나 대화 상자가 열려 있습니다. 이 작업은 중단되지 않습니다. 복사가 끝날 때까지 기다리거나 대화 상자를 닫은 다음 다시 시도하세요.

en.KeepSettings=Keep your RSExplorer settings?
zh_CN.KeepSettings=是否保留 RSExplorer 的设置？
zh_TW.KeepSettings=要保留 RSExplorer 的設定嗎？
ja.KeepSettings=RSExplorer の設定を残しますか？
ko.KeepSettings=RSExplorer 설정을 유지하시겠습니까?
en.KeepSettingsText=If you keep them, your tabs, views and other settings are there again when you reinstall RSExplorer. Pins and whatever else you share with File Explorer stay either way.
zh_CN.KeepSettingsText=保留后，如果以后重新安装，标签页、视图等设置都还在。固定的文件夹等与文件资源管理器共用的内容不受影响。
zh_TW.KeepSettingsText=保留後，如果日後重新安裝，索引標籤、檢視等設定都還在。釘選的資料夾等與檔案總管共用的內容不受影響。
ja.KeepSettingsText=残しておくと、後で再インストールしたときに、タブや表示などの設定をそのまま使えます。ピン留めしたフォルダーなど、エクスプローラーと共有しているものは変わりません。
ko.KeepSettingsText=유지하면 나중에 다시 설치할 때 탭, 보기 등의 설정을 그대로 사용할 수 있습니다. 고정한 폴더처럼 파일 탐색기와 공유하는 항목은 바뀌지 않습니다.
en.Keep=&Keep settings
zh_CN.Keep=保留设置(&K)
zh_TW.Keep=保留設定(&K)
ja.Keep=設定を残す(&K)
ko.Keep=설정 유지(&K)
en.Delete=&Delete settings
zh_CN.Delete=删除设置(&D)
zh_TW.Delete=刪除設定(&D)
ja.Delete=設定を削除する(&D)
ko.Delete=설정 삭제(&D)

en.RemovingIntegration=Removing Windows integration...
zh_CN.RemovingIntegration=正在移除 Windows 集成...
zh_TW.RemovingIntegration=正在移除 Windows 整合...
ja.RemovingIntegration=Windows との連携を解除しています...
ko.RemovingIntegration=Windows 통합을 제거하는 중...

en.NotRestored=RSExplorer couldn't bring back your previous file manager, so nothing was removed.%n%nOpen RSExplorer, turn off Default file manager in RSExplorer Settings, and uninstall it again. If RSExplorer doesn't open, install it again first.
zh_CN.NotRestored=RSExplorer 无法还原以前的文件管理器，因此没有删除任何内容。%n%n请打开 RSExplorer，在“RSExplorer 设置”中关闭“默认文件管理器”，然后再卸载。如果 RSExplorer 打不开，请先重新安装。
zh_TW.NotRestored=RSExplorer 無法還原先前的檔案管理員，因此沒有移除任何項目。%n%n請開啟 RSExplorer，在 [RSExplorer 設定] 中關閉 [預設檔案管理員]，然後再解除安裝。如果 RSExplorer 無法開啟，請先重新安裝。
ja.NotRestored=以前のファイル マネージャーに戻せなかったため、何も削除していません。%n%nRSExplorer を開き、RSExplorer の設定で [既定のファイル マネージャー] をオフにしてから、もう一度アンインストールしてください。RSExplorer が開かない場合は、先に再インストールしてください。
ko.NotRestored=이전 파일 관리자를 복원할 수 없어 아무것도 제거하지 않았습니다.%n%nRSExplorer를 열고 RSExplorer 설정에서 기본 파일 관리자를 끈 다음 다시 제거하세요. RSExplorer가 열리지 않으면 먼저 다시 설치하세요.

en.ServiceLeft=The search service is still on this PC
zh_CN.ServiceLeft=搜索服务仍留在这台电脑上
zh_TW.ServiceLeft=搜尋服務仍留在這台電腦上
ja.ServiceLeft=検索サービスがこの PC に残っています
ko.ServiceLeft=검색 서비스가 이 PC에 남아 있습니다
en.ServiceLeftText=To turn off Fast search for this account, reinstall RSExplorer and use Settings. To remove the service and its index for everyone on this PC, run this command in PowerShell as an administrator.%n%n%1
zh_CN.ServiceLeftText=若只想为当前帐户关闭快速搜索，请重新安装 RSExplorer 并在设置中关闭。若要为这台电脑的所有用户移除服务和索引，请以管理员身份打开 PowerShell 并运行以下命令。%n%n%1
zh_TW.ServiceLeftText=若只要為目前的帳戶關閉快速搜尋，請重新安裝 RSExplorer 並在設定中關閉。若要為這部電腦的所有使用者移除服務和索引，請以系統管理員身分開啟 PowerShell 並執行下列命令。%n%n%1
ja.ServiceLeftText=このアカウントだけで高速検索を無効にするには、RSExplorer を再インストールして設定で無効にしてください。この PC のすべてのユーザーからサービスとインデックスを削除するには、管理者として PowerShell で次のコマンドを実行してください。%n%n%1
ko.ServiceLeftText=이 계정에서만 빠른 검색을 끄려면 RSExplorer를 다시 설치한 후 설정에서 끄세요. 이 PC의 모든 사용자에 대해 서비스와 색인을 제거하려면 관리자 권한으로 PowerShell에서 다음 명령을 실행하세요.%n%n%1

[Code]
const
  // The exit codes of RSExplorer.exe --close and --uninstall --quiet, see src/setup.rs.
  Failed = 1;
  StillBusy = 2;
  Ran = 4;
  HadWindows = 8;
  ServiceStays = 2;
  Registration = 'Software\RSExplorer\DefaultManagerV1';

var
  // How RSExplorer was found running: Ran, HadWindows or neither.
  Found: Integer;
  ServiceIsLeft, DeleteSettings: Boolean;

function IsDefaultFileManager(var Registered: String): Boolean;
begin
  Result := RegQueryStringValue(HKCU, Registration, 'Application', Registered) and
    SameText(Registered, ExpandConstant('{app}\RSExplorer.exe'));
end;

// The program, spelled as it is registered if it is the default file manager: it compares the two letter by letter.
function ProgramFile(Param: String): String;
begin
  if not IsDefaultFileManager(Result) then
    Result := ExpandConstant('{app}\RSExplorer.exe');
end;

function UnpackedByHand: Boolean;
var
  Sums: AnsiString;
begin
  Result := LoadStringFromFile(ExpandConstant('{app}\SHA256SUMS.txt'), Sums) and
    (Pos('*RSExplorer.exe', String(Sums)) > 0);
end;

// Runs a step of src/setup.rs and waits for it.
function Step(Tool, Parameters: String): Integer;
begin
  if not Exec(Tool, Parameters, '', SW_SHOWNORMAL, ewWaitUntilTerminated, Result) then begin
    Log('Not started: ' + SysErrorMessage(Result));
    Result := Failed;
  end;
  Log(Format('%s %s: %d', [Tool, Parameters, Result]));
end;

function SwitchGiven(Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    Result := Result or SameText(ParamStr(I), Name);
end;

// Closes RSExplorer. If it runs this setup by itself, no window is closed for that. False if it is still busy and the
// user, or a silent setup after half a minute, gives up on it.
function CloseProgram(Tool: String; Silent: Boolean): Boolean;
var
  Answer, Tries: Integer;
  Idle: String;
begin
  if SwitchGiven('/IDLE') then
    Idle := ' --idle';
  Tries := 0;
  repeat
    Answer := Step(Tool, '--close "' + ExpandConstant('{app}') + '"' + Idle);
    Found := Found or (Answer and (Ran or HadWindows));
    Result := (Answer and StillBusy) = 0;
    Tries := Tries + 1;
    if not Result then begin
      if Silent then begin
        if Tries = 3 then
          Exit;
      end else if TaskDialogMsgBox(CustomMessage('Busy'), CustomMessage('BusyText'), mbInformation, MB_RETRYCANCEL, [], 0) <> IDRETRY then
        Exit;
    end;
  until Result;
end;

// Version 0.1.0.0 of a file is version 0.1.0 of the program.
function Version(Packed: Int64): String;
begin
  Result := VersionToStr(Packed);
  if Copy(Result, Length(Result) - 1, 2) = '.0' then
    SetLength(Result, Length(Result) - 2);
end;

procedure InitializeWizard;
var
  Installed, New: Int64;
  Icon, Indent, Width, Down: Integer;
begin
  if GetPackedVersion(AddBackslash(WizardDirValue) + 'RSExplorer.exe', Installed) and
    StrToVersion('{#Version}', New) and (ComparePackedVersion(Installed, New) > 0) then
  begin
    Log('A newer version is installed: ' + VersionToStr(Installed));
    if not WizardSilent then
      MsgBox(FmtMessage(CustomMessage('Newer'), [Version(Installed), '{#Version}']), mbInformation, MB_OK);
    // Exit code 1.
    Abort;
  end;

  // The icon at the size of a large one, with room around it. The last page has it beside its title, in place of a
  // picture as high as the window.
  Icon := ScaleX(40);
  WizardForm.WizardSmallBitmapImage.SetBounds(WizardForm.MainPanel.Width - Icon - ScaleX(16),
    (WizardForm.MainPanel.Height - Icon) div 2, Icon, Icon);
  Icon := ScaleX(48);
  WizardForm.WizardBitmapImage2.Align := alNone;
  WizardForm.WizardBitmapImage2.Anchors := [akLeft, akTop];
  WizardForm.WizardBitmapImage2.SetBounds(ScaleX(24), ScaleY(24), Icon, Icon);
  Indent := Icon + ScaleX(48);
  Width := WizardForm.FinishedPage.Width - Indent - ScaleX(24);
  // One line in every language, beside the middle of the icon. Inno Setup puts the check box below the text later.
  WizardForm.FinishedHeadingLabel.SetBounds(Indent, ScaleY(36), Width, ScaleY(24));
  Down := ScaleY(84) - WizardForm.FinishedLabel.Top;
  WizardForm.FinishedLabel.SetBounds(Indent, ScaleY(84), Width, WizardForm.FinishedLabel.Height);
  WizardForm.RunList.SetBounds(Indent, WizardForm.RunList.Top + Down, Width, WizardForm.RunList.Height - Down);
end;

procedure CurPageChanged(CurPageID: Integer);
var
  About: String;
begin
  if CurPageID = wpReady then begin
    if FileExists(ExpandConstant('{app}\RSExplorer.exe')) then
      About := FmtMessage(CustomMessage('Again'), ['{#Version}'])
    else
      About := CustomMessage('New');
    WizardForm.ReadyLabel.Caption := About + #13#10#13#10 + SetupMessage(msgReadyLabel2b);
    WizardForm.ReadyLabel.Height := WizardForm.ReadyLabel.Parent.ClientHeight - WizardForm.ReadyLabel.Top;
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if FileExists(ExpandConstant('{app}\RSExplorer.exe')) then begin
    // The new program closes the old one, which may not know how to do it.
    ExtractTemporaryFile('RSExplorer.exe');
    // Exit code 7.
    if not CloseProgram(ExpandConstant('{tmp}\RSExplorer.exe'), WizardSilent) then
      Result := CustomMessage('Busy') + #13#10#13#10 + CustomMessage('BusyText');
  end;
end;

// Windows shows its question over this window, or on its own if setup has none.
function Owner(Window: HWND; Visible: Boolean): String;
begin
  Result := '';
  if Visible then
    Result := ' ' + IntToStr(Window);
end;

procedure StartAgain(Parameters: String);
var
  Error: Integer;
begin
  if not Exec(ProgramFile(''), Parameters, '', SW_SHOWNORMAL, ewNoWait, Error) then
    Log('Not started again: ' + SysErrorMessage(Error));
end;

procedure CurStepChanged(CurStep: TSetupStep);
var
  Registered: String;
begin
  if CurStep = ssPostInstall then begin
    // A fresh install never registers an account. RSExplorer checks membership and version before asking to update.
    if RegKeyExists(HKLM, 'SYSTEM\CurrentControlSet\Services\RSExplorerIndex') then begin
      WizardForm.StatusLabel.Caption := CustomMessage('UpdatingService');
      WizardForm.FilenameLabel.Caption := '';
      Step(ProgramFile(''), '--update-service' + Owner(WizardForm.Handle, WizardForm.Visible));
    end;

    // With an administrator's rights it would get them too, and could not answer Win+E.
    if (Found <> 0) and not IsAdmin then begin
      if IsDefaultFileManager(Registered) then
        StartAgain('--default-file-manager');
      // Otherwise the last page asks.
      if WizardSilent and ((Found and HadWindows) <> 0) then
        StartAgain('');
    end;
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  Tool, Registered: String;
begin
  Tool := ExpandConstant('{app}\RSExplorer.exe');
  case CurUninstallStep of
    // Before anything is removed. Abort leaves everything as it is.
    usAppMutexCheck: begin
      if UninstallSilent then
        DeleteSettings := SwitchGiven('/DELETESETTINGS')
      else
        DeleteSettings := TaskDialogMsgBox(CustomMessage('KeepSettings'), CustomMessage('KeepSettingsText'),
          mbConfirmation, MB_YESNO, [CustomMessage('Keep'), CustomMessage('Delete')], 0) = IDNO;
      if FileExists(Tool) and not CloseProgram(Tool, UninstallSilent) then
        Abort;
    end;
    usUninstall: begin
      if FileExists(Tool) or IsDefaultFileManager(Registered) then begin
        UninstallProgressForm.StatusLabel.Caption := CustomMessage('RemovingIntegration');
        case Step(Tool, '--uninstall --quiet' + Owner(UninstallProgressForm.Handle, UninstallProgressForm.Visible)) of
          Failed: begin
            if not UninstallSilent then
              MsgBox(CustomMessage('NotRestored'), mbError, MB_OK);
            Abort;
          end;
          ServiceStays:
            ServiceIsLeft := True;
        end;
        UninstallProgressForm.StatusLabel.Caption := FmtMessage(SetupMessage(msgStatusUninstalling), ['RSExplorer']);
      end;
    end;
    usPostUninstall:
      if DeleteSettings then
        DelTree(ExpandConstant('{localappdata}\RSExplorer'), True, True, True);
    usDone: begin
      Tool := ExpandConstant('{commonpf}\RSExplorer search index\rsexplorer-index.exe');
      if ServiceIsLeft then
        Log('The search service is still installed: ' + Tool);
      if ServiceIsLeft and not UninstallSilent then
        TaskDialogMsgBox(CustomMessage('ServiceLeft'),
          FmtMessage(CustomMessage('ServiceLeftText'), ['& "' + Tool + '" uninstall']), mbInformation, MB_OK, [], 0);
    end;
  end;
end;
