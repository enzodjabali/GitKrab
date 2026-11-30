[Setup]
AppId={{6E98D476-ED09-42DB-B8E0-C29C425E4448}
AppName=Gitrsui
AppVersion={#AppVersion}
AppVerName=Gitrsui {#AppVersion}
DefaultDirName={autopf}\Gitrsui
DefaultGroupName=Gitrsui
DisableProgramGroupPage=yes
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=Gitrsui-{#AppVersion}-x64-setup
SetupIconFile=..\..\assets\brand\gitrsui.ico
UninstallDisplayIcon={app}\gitrsui.exe
UninstallDisplayName=Gitrsui
VersionInfoDescription=Gitrsui Setup
VersionInfoProductName=Gitrsui
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Binary}"; DestDir: "{app}"; DestName: "gitrsui.exe"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Gitrsui"; Filename: "{app}\gitrsui.exe"
Name: "{autodesktop}\Gitrsui"; Filename: "{app}\gitrsui.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\gitrsui.exe"; Description: "{cm:LaunchProgram,Gitrsui}"; Flags: nowait postinstall skipifsilent

[Code]
function InitializeSetup(): Boolean;
begin
  if FileSearch('git.exe', GetEnv('PATH')) = '' then
    SuppressibleMsgBox('Gitrsui works with Git. Install Git for Windows from https://git-scm.com/download/win before opening a repository.', mbInformation, MB_OK, IDOK);
  Result := True;
end;
