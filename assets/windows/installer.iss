; The Windows installer of booru-manager, made with Inno Setup 6. It is not
; compiled by hand: package.ps1 builds the app and says what goes in.
#if !Defined(Version) || !Defined(Files) || !Defined(Out)
  #error Run package.ps1, which gives the version and the folders
#endif

[Setup]
; What an update is recognised by. It never changes.
AppId={{B4214E5D-1D3E-4B74-A582-17791AD67331}
AppName=booru-manager
AppVersion={#Version}
AppPublisher=NgNority
; For the current user, so that no administrator rights are needed.
PrivilegesRequired=lowest
DefaultDirName={autopf}\booru-manager
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir={#Out}
OutputBaseFilename=booru-manager-{#Version}-windows-x64-setup
SetupIconFile=..\icon\booru-manager.ico
UninstallDisplayIcon={app}\booru-manager.exe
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
Name: "{autoprograms}\booru-manager"; Filename: "{app}\booru-manager.exe"
Name: "{autodesktop}\booru-manager"; Filename: "{app}\booru-manager.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\booru-manager.exe"; Description: "{cm:LaunchProgram,booru-manager}"; Flags: nowait postinstall skipifsilent
