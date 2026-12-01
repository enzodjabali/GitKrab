[Setup]
AppId={{6E98D476-ED09-42DB-B8E0-C29C425E4448}
AppName=GitKrab
AppVersion={#AppVersion}
AppVerName=GitKrab {#AppVersion}
AppPublisher=edj-labs
AppCopyright=Copyright (C) 2026 edj-labs
DefaultDirName={autopf}\GitKrab
DefaultGroupName=GitKrab
DisableProgramGroupPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=GitKrab-{#AppVersion}-x64-setup
SetupIconFile=..\..\assets\brand\gitkrab.ico
UninstallDisplayIcon={app}\gitkrab.exe
UninstallDisplayName=GitKrab
VersionInfoCompany=edj-labs
VersionInfoDescription=GitKrab Setup
VersionInfoProductName=GitKrab
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[InstallDelete]
Type: files; Name: "{app}\gitrsui.exe"
Type: files; Name: "{autoprograms}\Gitrsui.lnk"
Type: files; Name: "{autodesktop}\Gitrsui.lnk"

[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "gitkrab.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\GitKrab"; Filename: "{app}\gitkrab.exe"
Name: "{autodesktop}\GitKrab"; Filename: "{app}\gitkrab.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\gitkrab.exe"; Description: "{cm:LaunchProgram,GitKrab}"; Flags: nowait postinstall skipifsilent

[Code]
function InitializeSetup(): Boolean;
begin
  if FileSearch('git.exe', GetEnv('PATH')) = '' then
    SuppressibleMsgBox('GitKrab works with Git. Install Git for Windows from https://git-scm.com/download/win before opening a repository.', mbInformation, MB_OK, IDOK);
  Result := True;
end;
