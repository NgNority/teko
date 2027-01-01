; The Windows installer of Teko, made with Inno Setup 6. It is not
; compiled by hand: package.ps1 builds the app and says what goes in.
#if !Defined(Version) || !Defined(Files) || !Defined(Out)
  #error Run package.ps1, which gives the version and the folders
#endif

[Setup]
; What an update is recognised by. It never changes.
AppId={{B4214E5D-1D3E-4B74-A582-17791AD67331}
AppName=Teko
AppVersion={#Version}
AppPublisher=NgNority
; For the current user, so that no administrator rights are needed.
PrivilegesRequired=lowest
DefaultDirName={autopf}\Teko
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#Out}
OutputBaseFilename=teko-{#Version}-windows-x64-setup
SetupIconFile=..\icon\teko.ico
UninstallDisplayIcon={app}\teko.exe
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Files}\*"; DestDir: "{app}"; Flags: ignoreversion

; The library, settings and downloaded taggers are kept elsewhere, and stay when
; the app is uninstalled.
[Icons]
Name: "{autoprograms}\Teko"; Filename: "{app}\teko.exe"
Name: "{autodesktop}\Teko"; Filename: "{app}\teko.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\teko.exe"; Description: "{cm:LaunchProgram,Teko}"; Flags: nowait postinstall skipifsilent

[Code]
// The app was called booru-manager up to version 0.1.0, and an update keeps
// AppId. So that one is uninstalled first, which removes only what its setup
// added, and Teko takes a folder of its own name.
const
  PreviousKey = 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{B4214E5D-1D3E-4B74-A582-17791AD67331}_is1';

procedure InitializeWizard;
var
  Folder: String;
begin
  // A folder the user chose by another name is kept.
  Folder := RemoveBackslashUnlessRoot(WizardForm.DirEdit.Text);
  if CompareText(ExtractFileName(Folder), 'booru-manager') = 0 then
    WizardForm.DirEdit.Text := ExpandConstant('{autopf}\Teko');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Folder, Program_, Uninstaller: String;
  Code: Integer;
begin
  Result := '';
  if not RegQueryStringValue(HKA, PreviousKey, 'Inno Setup: App Path', Folder) then
    exit;
  Program_ := AddBackslash(Folder) + 'booru-manager.exe';
  if not FileExists(Program_) then
    exit;
  // A program that is running cannot be deleted.
  if not DeleteFile(Program_) then
  begin
    Result := 'booru-manager is open. Close it, then run this setup again.';
    exit;
  end;
  if RegQueryStringValue(HKA, PreviousKey, 'UninstallString', Uninstaller) then
    Exec(RemoveQuotes(Uninstaller), '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '',
      SW_HIDE, ewWaitUntilTerminated, Code);
end;
