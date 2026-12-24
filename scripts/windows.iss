; Bộ cài Windows (Inno Setup). Cài cho riêng người dùng, không cần quyền quản trị.
; Gọi từ scripts/release-windows.sh với /DVersion, /DSource, /DOut.
[Setup]
AppId={{7E3B0C52-6E0D-4C3E-9B55-2C1F4A2D8E10}
AppName=Esu IDE
AppVersion={#Version}
AppPublisher=Esu IDE
AppPublisherURL=https://github.com/ezcon-dev/ezcon-ide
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
; App tự cập nhật gọi bộ cài với /RELAUNCH=1: cài xong mở lại luôn.
Filename: "{app}\esu.exe"; Flags: nowait; Check: Relaunch

[Code]
function OpenProcess(Access: DWORD; Inherit: BOOL; Id: DWORD): THandle; external 'OpenProcess@kernel32.dll stdcall';
function WaitForSingleObject(H: THandle; Ms: DWORD): DWORD; external 'WaitForSingleObject@kernel32.dll stdcall';
function CloseHandle(H: THandle): BOOL; external 'CloseHandle@kernel32.dll stdcall';

function Relaunch: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

{ Đợi app gọi mình thoát hẳn (tối đa 60 giây) rồi mới ghi đè file. $100000 là quyền SYNCHRONIZE. }
function InitializeSetup: Boolean;
var
  Id: Integer;
  H: THandle;
begin
  Id := StrToIntDef(ExpandConstant('{param:WAITPID|0}'), 0);
  if Id > 0 then
  begin
    H := OpenProcess($100000, False, Id);
    if H <> 0 then
    begin
      WaitForSingleObject(H, 60000);
      CloseHandle(H);
    end;
  end;
  Result := True;
end;
