; Bộ cài Windows (Inno Setup). Cài cho riêng người dùng, không cần quyền quản trị.
; Gọi từ scripts/release-windows.sh với /DVersion, /DSource, /DOut.
[Setup]
AppId={{7E3B0C52-6E0D-4C3E-9B55-2C1F4A2D8E10}
AppName=Esu IDE
AppVersion={#Version}
AppPublisher=Esu IDE
DefaultDirName={autopf}\Esu IDE
DefaultGroupName=Esu IDE
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
SetupIconFile=..\assets\AppIcon.ico
UninstallDisplayIcon={app}\esu.exe
OutputDir={#Out}
OutputBaseFilename=Esu-IDE-{#Version}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[InstallDelete]
Type: filesandordirs; Name: "{app}\resources"

[Files]
Source: "{#Source}\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[Icons]
Name: "{group}\Esu IDE"; Filename: "{app}\esu.exe"
Name: "{autodesktop}\Esu IDE"; Filename: "{app}\esu.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\esu.exe"; Description: "{cm:LaunchProgram,Esu IDE}"; Flags: nowait postinstall skipifsilent
