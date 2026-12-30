; The installer of Nyx. build.ps1 compiles it and hands over the version and the folder with the
; files; the name it makes is the one that crates/update/src/lib.rs looks for in a release.
#ifndef AppVersion
  #error Run installer\build.ps1, which knows the version.
#endif
#ifndef Files
  #error Run installer\build.ps1, which gathers the files.
#endif

[Setup]
; Never changes: an update finds what is installed by it.
AppId={{58951DE3-334A-4781-A3E0-FF1674129425}
AppName=Nyx
AppVersion={#AppVersion}
AppVerName=Nyx {#AppVersion}
AppPublisher=GearTech
AppPublisherURL=https://github.com/Gear2Head/nyx
AppSupportURL=https://github.com/Gear2Head/nyx/issues
VersionInfoVersion={#AppVersion}
OutputBaseFilename=Nyx-Setup-{#AppVersion}-x64
SetupIconFile=..\crates\hub\assets\nyx.ico
UninstallDisplayIcon={app}\nyx.exe
; For this user alone, under %LOCALAPPDATA%\Programs, so no administrator is asked for.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Nyx
DisableProgramGroupPage=yes
MinVersion=10.0.22000
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; The mutex of crates/hub/src/win.rs: Nyx must be closed before its files are replaced or removed.
AppMutex=Local\GearTech.Nyx
SetupMutex=Local\GearTech.Nyx.Setup
RestartApplications=no
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ShowLanguageDialog=auto

[Languages]
Name: "tr"; MessagesFile: "compiler:Languages\Turkish.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
tr.AskData=Ayarların, Nyx'in hafızası, günlükler ve indirilen modeller hâlâ bu bilgisayarda. Bunlar da silinsin mi?%n%nSilinenler geri gelmez. Nyx'i yeniden kuracaksan "Hayır" de.
en.AskData=Your settings, Nyx's memory, the logs and the downloaded models are still on this computer. Delete them too?%n%nThey cannot be brought back. Choose "No" if you will install Nyx again.
tr.GoBack=Nyx'i önceki sürüme döndür
en.GoBack=Go back to the previous Nyx
tr.DataLeft=Bazı dosyalar silinemedi. Şu klasörlere kendin bakabilirsin:
en.DataLeft=Some files could not be deleted. You can look into these folders yourself:
tr.AskHooks=Claude Code'un ayarlarında bu Nyx'e giden bağlantılar var; Nyx kaldırılınca hata verirler. Önce Nyx'i açıp "Ajanlar" penceresinden bağlantıyı kes.%n%nYine de şimdi kaldırılsın mı?
en.AskHooks=The settings of Claude Code hold connections to this Nyx, which fail once it is gone. Open Nyx first and disconnect in the "Ajanlar" window.%n%nUninstall now anyway?

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Files}\nyx.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Files}\nyxfall.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Files}\licenses\*"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Nyx"; Filename: "{app}\nyx.exe"
Name: "{autodesktop}\Nyx"; Filename: "{app}\nyx.exe"; Tasks: desktopicon
; The copy that Nyx made of herself before this update (crates/hub/src/rollback.rs).
Name: "{autoprograms}\{cm:GoBack}"; Filename: "{localappdata}\GearTech\Nyx\previous\nyx.exe"; Parameters: "--restore ""{app}"""; Check: PreviousKept

[UninstallDelete]
Type: filesandordirs; Name: "{localappdata}\GearTech\Nyx\previous"

[Run]
Filename: "{app}\nyx.exe"; Description: "{cm:LaunchProgram,Nyx}"; Flags: nowait postinstall skipifsilent

[Code]
const
  NyxMutex = 'Local\GearTech.Nyx';
  RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run';
  UpdateWait = 30000;
  UpdatePoll = 200;

{ The updater starts this file and only then ends Nyx, so the end is waited for instead of asking
  the user to close what is closing already. Setup asks as usual if Nyx is still there after that. }
function InitializeSetup: Boolean;
var
  Waited: Integer;
begin
  Waited := 0;
  if CompareText(ExpandConstant('{src}'), ExpandConstant('{localappdata}\GearTech\Nyx\updates')) = 0 then
    while CheckForMutexes(NyxMutex) and (Waited < UpdateWait) do
    begin
      Sleep(UpdatePoll);
      Waited := Waited + UpdatePoll;
    end;
  Result := True;
end;

function PreviousKept: Boolean;
begin
  Result := FileExists(ExpandConstant('{localappdata}\GearTech\Nyx\previous\nyx.exe'));
end;

{ Whether Claude Code still calls the Nyx that is being removed (crates/bridge/src/setup.rs). }
function HooksLeft: Boolean;
var
  Folder, Exe, Text: String;
  Settings: AnsiString;
begin
  Folder := GetEnv('CLAUDE_CONFIG_DIR');
  if Folder = '' then
    Folder := AddBackslash(GetEnv('USERPROFILE')) + '.claude';
  Exe := ExpandConstant('{app}\nyx.exe');
  Result := False;
  if LoadStringFromFile(AddBackslash(Folder) + 'settings.json', Settings) then
  begin
    { Nyx writes its path with slashes; the backslashes of an edited one are doubled in JSON. }
    Text := UTF8Decode(Settings);
    StringChangeEx(Text, '\\', '/', True);
    StringChangeEx(Exe, '\', '/', True);
    Result := Pos(Lowercase(Exe), Lowercase(Text)) > 0;
  end;
end;

function InitializeUninstall: Boolean;
begin
  Result := UninstallSilent or not HooksLeft
    or (MsgBox(CustomMessage('AskHooks'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES);
end;

{ The start with Windows, which Nyx itself turns on; one that belongs to another copy stays. }
procedure RemoveAutostart;
var
  Command: String;
begin
  if RegQueryStringValue(HKCU, RunKey, 'Nyx', Command)
    and (Pos(Lowercase(ExpandConstant('"{app}\nyx.exe"')), Lowercase(Command)) = 1) then
    RegDeleteValue(HKCU, RunKey, 'Nyx');
end;

{ What the user made with Nyx goes only at a "yes" to this very question. }
procedure AskForData;
var
  Local, Roaming: String;
begin
  Local := ExpandConstant('{localappdata}\GearTech\Nyx');
  Roaming := ExpandConstant('{userappdata}\GearTech\Nyx');
  if UninstallSilent or not (DirExists(Local) or DirExists(Roaming)) then
    Exit;
  if MsgBox(CustomMessage('AskData'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) <> IDYES then
    Exit;
  DelTree(Local, True, True, True);
  DelTree(Roaming, True, True, True);
  if DirExists(Local) or DirExists(Roaming) then
    MsgBox(CustomMessage('DataLeft') + #13#10#13#10 + Local + #13#10 + Roaming, mbError, MB_OK);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  case CurUninstallStep of
    usUninstall: RemoveAutostart;
    usPostUninstall: AskForData;
  end;
end;
