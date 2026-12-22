; brizna's installer, for the current user only (Inno Setup, pinned in
; xtask\src\inno.rs). `cargo xtask dist` compiles it and passes Version and
; Stage, the folder with the files. Design: docs\phase-5\m03-installer.md.
;
; /DTest builds a variant that shares no name with a real brizna, to try the
; script on a machine that has one. Folder also names the Explorer entry's keys.

#ifdef Test
  #define Id "zgarciaa.brizna.test"
  #define Name "brizna (installer test)"
  #define Folder "brizna-installer-test"
#else
  #define Id "zgarciaa.brizna"
  #define Name "brizna"
  #define Folder "brizna"
#endif
#define Repo "https://github.com/zgarciaa/brizna"

[Setup]
; Never to change: an update finds the installed brizna by it.
AppId={#Id}
AppName={#Name}
AppVersion={#Version}
AppVerName={#Name} {#Version}
AppPublisher=zgarciaa
AppPublisherURL={#Repo}
AppSupportURL={#Repo}/issues
AppUpdatesURL={#Repo}/releases
VersionInfoVersion={#Version}
UninstallDisplayName={#Name}
UninstallDisplayIcon={app}\brizna.exe
; No administrator, and no "for all users" to choose.
PrivilegesRequired=lowest
MinVersion=10.0.17763
SetupArchitecture=x64
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
DefaultDirName={autopf}\{#Folder}
DisableProgramGroupPage=yes
DisableReadyPage=yes
; The Restart Manager would close an open brizna and all that runs in it.
; The script checks the files instead (FreeToChange).
CloseApplications=no
RestartApplications=no
WizardStyle=modern dynamic
SetupIconFile=..\assets\icon\brizna.ico
Compression=lzma2/max
SolidCompression=yes

[Messages]
; The page is the last one before installing: no Ready page.
SelectTasksLabel2=Select the additional tasks you want Setup to perform while installing [name], then click Install.

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; Flags: unchecked
Name: "openhere"; Description: "Add ""&Open brizna here"" to Explorer (on Windows 11, under Show more options)"; Flags: unchecked

[Dirs]
; Removed when uninstalling, if empty, also when it was there before.
Name: "{app}"; Flags: uninsalwaysuninstall

; The zip's files but README.txt (`dist` compares them). A file that a
; release stops shipping goes in an [InstallDelete] section, by name.
[Files]
Source: "{#Stage}\brizna.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\conpty.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\OpenConsole.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Stage}\THIRD-PARTY.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; Not in the program's folder: a program running there would hold it.
Name: "{autoprograms}\{#Name}"; Filename: "{app}\brizna.exe"; WorkingDir: "{%USERPROFILE}"
Name: "{autodesktop}\{#Name}"; Filename: "{app}\brizna.exe"; WorkingDir: "{%USERPROFILE}"; Tasks: desktopicon

; "Open brizna here" on a folder, on the background of an open one and on a
; drive. The \. keeps the backslash that ends a drive's root from taking the
; quote with it. An update without the box takes away what one with it wrote.
#define Verb(Place) "Software\Classes\" + Place + "\shell\" + Folder
#sub OpenHere
  #define Key Verb(Places[I])
Root: HKCU; Subkey: "{#Key}"; ValueType: string; ValueData: "Open {#Name} here"; Flags: uninsdeletekey; Tasks: openhere
Root: HKCU; Subkey: "{#Key}"; ValueType: string; ValueName: "Icon"; ValueData: """{app}\brizna.exe"""; Tasks: openhere
Root: HKCU; Subkey: "{#Key}\command"; ValueType: string; ValueData: "{code:OpenHereCommand}"; Tasks: openhere
Root: HKCU; Subkey: "{#Key}"; ValueType: none; Flags: deletekey dontcreatekey; Tasks: not openhere; Check: IsOurVerb('{#Key}')
#endsub
#dim Places[3] {"Directory", "Directory\Background", "Drive"}
#define I
[Registry]
#for {I = 0; I < 3; I++} OpenHere

[Run]
Filename: "{app}\brizna.exe"; WorkingDir: "{%USERPROFILE}"; Description: "Launch brizna"; Flags: postinstall nowait skipifsilent

[Code]
const
  ReparsePoint = $400;

var
  { The uninstalled copy was portable: the data in the profile is not its. }
  WasPortable: Boolean;

{ Whether a process has File loaded: Windows then refuses to open it for
  writing. Nothing is written. }
function InUse(const File: String): Boolean;
var
  Stream: TFileStream;
begin
  Result := False;
  if not FileExists(File) then
    Exit;
  try
    Stream := TFileStream.Create(File, fmOpenReadWrite or fmShareDenyNone);
    Stream.Free;
  except
    Result := True;
  end;
end;

function AnyInUse(const Dir: String): Boolean;
begin
  Result := InUse(Dir + '\brizna.exe') or InUse(Dir + '\conpty.dll') or InUse(Dir + '\OpenConsole.exe');
end;

{ Whether no brizna runs from Dir, asking to close it until none does or the
  user cancels. Silent with /SUPPRESSMSGBOXES, it takes Cancel. }
function FreeToChange(const Dir: String): Boolean;
var
  Tries: Integer;
begin
  Result := False;
  repeat
    { An antivirus can hold a file for a moment: insist for two seconds. }
    Tries := 0;
    while AnyInUse(Dir) and (Tries < 20) do
    begin
      Sleep(100);
      Tries := Tries + 1;
    end;
    if Tries < 20 then
    begin
      Result := True;
      Exit;
    end;
  until SuppressibleMsgBox('brizna is open.' + #13#10#13#10 +
    'Close its windows when you are done with what is running in them, then choose Try again. ' +
    'Cancel leaves brizna as it is.', mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY;
end;

{ The same existing folder, whichever way each path is written. }
function SameFolder(const A, B: String): Boolean;
begin
  Result := CompareText(GetShortName(RemoveBackslashUnlessRoot(ExpandFileName(A))),
    GetShortName(RemoveBackslashUnlessRoot(ExpandFileName(B)))) = 0;
end;

{ Where brizna keeps its files: under Variable, APPDATA or LOCALAPPDATA, as
  brizna itself reads it. Empty when it is not set. }
function DataFolder(const Variable: String): String;
begin
  Result := GetEnv(Variable);
  if Result <> '' then
    Result := AddBackslash(Result) + '{#Folder}';
end;

{ Whether Dir is the data folder under Variable or is inside it. }
function InDataFolder(Dir: String; const Variable: String): Boolean;
var
  Base, Parent: String;
begin
  Result := False;
  Base := GetEnv(Variable);
  if Base = '' then
    Exit;
  Dir := RemoveBackslashUnlessRoot(ExpandFileName(Dir));
  Parent := ExtractFileDir(Dir);
  while (Parent <> Dir) and (Parent <> '') do
  begin
    if (CompareText(ExtractFileName(Dir), '{#Folder}') = 0) and SameFolder(Parent, Base) then
    begin
      Result := True;
      Exit;
    end;
    Dir := Parent;
    Parent := ExtractFileDir(Dir);
  end;
end;

{ Whether Dir is where Setup installed brizna. }
function InstalledIn(const Dir: String): Boolean;
var
  Installed: String;
begin
  Result := RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{#Id}_is1',
    'InstallLocation', Installed) and (Installed <> '') and SameFolder(Installed, Dir);
end;

{ Why brizna cannot be installed in Dir, or nothing. }
function Refused(const Dir: String): String;
begin
  Result := '';
  if InDataFolder(Dir, 'APPDATA') or InDataFolder(Dir, 'LOCALAPPDATA') then
    Result := 'brizna keeps its settings and history in this folder. Choose another one for the program.'
  else if FileExists(AddBackslash(Dir) + 'portable') and not InstalledIn(Dir) then
    Result := 'This folder has a portable copy of brizna. Choose another one.';
end;

{ What Explorer runs, with the folder as %V. }
function OpenHereCommand(Param: String): String;
begin
  Result := ExpandConstant('"{app}\brizna.exe" --cwd "%V\."');
end;

{ Whether Key, an entry of Explorer, starts this brizna: one somebody else
  wrote under the same name is not Setup's to delete. }
function IsOurVerb(Key: String): Boolean;
var
  Command: String;
begin
  Result := RegQueryStringValue(HKCU, Key + '\command', '', Command) and
    (CompareText(Command, OpenHereCommand('')) = 0);
end;

procedure CurPageChanged(CurPageID: Integer);
begin
  if CurPageID = wpSelectTasks then
    WizardForm.NextButton.Caption := SetupMessage(msgButtonInstall);
end;

function NextButtonClick(CurPageID: Integer): Boolean;
var
  Why: String;
begin
  Result := True;
  { Silent, PrepareToInstall says it. }
  if (CurPageID <> wpSelectDir) or WizardSilent then
    Exit;
  Why := Refused(WizardDirValue);
  if Why <> '' then
  begin
    MsgBox(Why, mbError, MB_OK);
    Result := False;
  end;
end;

{ Before any file is copied. A reason here stops Setup, with exit code 7 when
  silent. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := Refused(ExpandConstant('{app}'));
  if (Result = '') and not FreeToChange(ExpandConstant('{app}')) then
    Result := 'brizna is open. Nothing was changed.';
end;

function InitializeUninstall: Boolean;
begin
  WasPortable := FileExists(ExpandConstant('{app}\portable'));
  Result := FreeToChange(ExpandConstant('{app}'));
end;

{ A link to another place, which is not brizna's to empty. }
function IsLink(const Path: String): Boolean;
var
  Found: TFindRec;
begin
  Result := False;
  if FindFirst(Path, Found) then
  begin
    Result := (Found.Attributes and ReparsePoint) <> 0;
    FindClose(Found);
  end;
end;

{ Deletes File of the data folder under Variable, and what an interrupted
  write of it leaves (File.*.tmp). A folder on the way that is a link is left
  alone, with all it holds. }
procedure DeleteDataFile(const Variable, File: String);
var
  Folder, Path: String;
begin
  Folder := DataFolder(Variable);
  if Folder = '' then
    Exit;
  Path := ExtractFileDir(Folder + '\' + File);
  while Length(Path) >= Length(Folder) do
  begin
    if IsLink(Path) then
      Exit;
    Path := ExtractFileDir(Path);
  end;
  DeleteFile(Folder + '\' + File);
  DelTree(Folder + '\' + File + '.*.tmp', False, True, False);
end;

{ Removes the data folder under Variable, or Sub in it, if it is empty. }
procedure RemoveDataFolder(const Variable, Sub: String);
var
  Folder: String;
begin
  Folder := DataFolder(Variable);
  if (Folder <> '') and not IsLink(Folder) and not IsLink(Folder + Sub) then
    RemoveDir(Folder + Sub);
end;

{ Every file brizna writes, by name, and then its folders if they are empty:
  what a user put there stays. Tests in crates\config\src\lib.rs and
  crates\app\src\shell.rs compare the list with brizna's. }
procedure DeleteData;
begin
  DeleteDataFile('APPDATA', 'config.toml');
  DeleteDataFile('APPDATA', 'window.toml');
  DeleteDataFile('LOCALAPPDATA', 'history');
  DeleteDataFile('LOCALAPPDATA', 'shell\brizna.ps1');
  DeleteDataFile('LOCALAPPDATA', 'shell\brizna.sh');
  DeleteDataFile('LOCALAPPDATA', 'shell\brizna.bash');
  DeleteDataFile('LOCALAPPDATA', 'shell\zsh\.zshenv');
  DeleteDataFile('LOCALAPPDATA', 'shell\zsh\.zprofile');
  DeleteDataFile('LOCALAPPDATA', 'shell\zsh\.zshrc');
  DeleteDataFile('LOCALAPPDATA', 'shell\zsh\.zlogin');
  RemoveDataFolder('LOCALAPPDATA', '\shell\zsh');
  RemoveDataFolder('LOCALAPPDATA', '\shell');
  RemoveDataFolder('LOCALAPPDATA', '');
  RemoveDataFolder('APPDATA', '');
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep <> usPostUninstall) or WasPortable or UninstallSilent then
    Exit;
  if not DirExists(DataFolder('APPDATA')) and not DirExists(DataFolder('LOCALAPPDATA')) then
    Exit;
  if MsgBox('Delete your brizna settings and command history too?' + #13#10#13#10 +
    'Copies of brizna that are not portable use them as well.', mbConfirmation,
    MB_YESNO or MB_DEFBUTTON2) = IDYES then
    DeleteData;
end;
