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
ChangesEnvironment=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
Name: "addtopath"; Description: "Add GitKrab to the PATH to open repositories with gitkrab <path> from a terminal"; GroupDescription: "Command line:"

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
const
  SystemEnvironmentKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';
  UserEnvironmentKey = 'Environment';
  PathValue = 'Path';

function InitializeSetup(): Boolean;
begin
  if FileSearch('git.exe', GetEnv('PATH')) = '' then
    SuppressibleMsgBox('GitKrab works with Git. Install Git for Windows from https://git-scm.com/download/win before opening a repository.', mbInformation, MB_OK, IDOK);
  Result := True;
end;

function EnvironmentRoot(): Integer;
begin
  if IsAdminInstallMode then
    Result := HKEY_LOCAL_MACHINE
  else
    Result := HKEY_CURRENT_USER;
end;

function EnvironmentKey(): String;
begin
  if IsAdminInstallMode then
    Result := SystemEnvironmentKey
  else
    Result := UserEnvironmentKey;
end;

function ReadPath(): String;
var
  Paths: String;
begin
  if not RegQueryStringValue(EnvironmentRoot(), EnvironmentKey(), PathValue, Paths) then
    Paths := '';
  Result := Paths;
end;

function SameFolder(Entry, Folder: String): Boolean;
begin
  Result := CompareText(RemoveBackslashUnlessRoot(Trim(Entry)), RemoveBackslashUnlessRoot(Folder)) = 0;
end;

function TakeEntry(var Rest: String): String;
var
  Separator: Integer;
begin
  Separator := Pos(';', Rest);
  if Separator = 0 then
  begin
    Result := Rest;
    Rest := '';
  end
  else
  begin
    Result := Copy(Rest, 1, Separator - 1);
    Rest := Copy(Rest, Separator + 1, Length(Rest));
  end;
end;

function WithoutFolder(Paths, Folder: String): String;
var
  Rest, Entry: String;
begin
  Result := '';
  Rest := Paths;
  while Rest <> '' do
  begin
    Entry := TakeEntry(Rest);
    if (Entry <> '') and not SameFolder(Entry, Folder) then
    begin
      if Result <> '' then
        Result := Result + ';';
      Result := Result + Entry;
    end;
  end;
end;

function ListsFolder(Paths, Folder: String): Boolean;
var
  Rest: String;
begin
  Result := False;
  Rest := Paths;
  while (Rest <> '') and not Result do
    Result := SameFolder(TakeEntry(Rest), Folder);
end;

procedure AddInstallFolderToPath();
var
  Paths, Folder: String;
begin
  Paths := ReadPath();
  Folder := ExpandConstant('{app}');
  if ListsFolder(Paths, Folder) then
    exit;
  if (Paths <> '') and (Copy(Paths, Length(Paths), 1) <> ';') then
    Paths := Paths + ';';
  RegWriteExpandStringValue(EnvironmentRoot(), EnvironmentKey(), PathValue, Paths + Folder);
end;

procedure RemoveInstallFolderFromPath();
var
  Paths, Folder: String;
begin
  Paths := ReadPath();
  Folder := ExpandConstant('{app}');
  if ListsFolder(Paths, Folder) then
    RegWriteExpandStringValue(EnvironmentRoot(), EnvironmentKey(), PathValue, WithoutFolder(Paths, Folder));
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('addtopath') then
      AddInstallFolderToPath()
    else
      RemoveInstallFolderFromPath();
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveInstallFolderFromPath();
end;
