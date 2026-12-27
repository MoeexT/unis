; unis installer (Inno Setup 6.7.4 or later).
;
; Build through scripts\build-release.ps1. Supports both x64 and arm64 builds,
; English and Simplified Chinese UI, high-DPI modern wizard styling, optional
; per-user CLI PATH registration, setup logging, and atomic executable swap
; backup/rollback during in-place upgrades.
;
; Silent install:
;   unis-<version>-<arch>-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
; Add /LAUNCH to start unis after a silent install.

#if Ver < EncodeVer(6,7,4)
  #error Inno Setup 6.7.4 or later is required.
#endif

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef VersionInfoVersion
  #define VersionInfoVersion "0.0.0"
#endif
#ifndef Arch
  #define Arch "x64"
#endif
#ifndef SourceExe
  #error Pass /DSourceExe=<path to unis.exe>.
#endif
#ifndef SourceShim
  #define SourceShim ""
#endif
#ifndef LicenseFile
  #error Pass /DLicenseFile=<path to LICENSE>.
#endif

[Setup]
AppId={{2FB128EA-E184-42FA-B787-C5F180EC001A}
AppName=unis
AppVersion={#AppVersion}
AppVerName=unis {#AppVersion}
AppPublisher=unis contributors
VersionInfoVersion={#VersionInfoVersion}
VersionInfoProductName=unis
VersionInfoProductVersion={#VersionInfoVersion}
VersionInfoCompany=unis contributors
VersionInfoDescription=unis setup ({#Arch})
DefaultDirName={autopf}\unis
DefaultGroupName=unis
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
#if Arch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif
MinVersion=10.0.17763
OutputDir=.
OutputBaseFilename=unis-{#AppVersion}-{#Arch}-setup
SetupIconFile=..\assets\unis.ico
UninstallDisplayIcon={app}\unis.exe
UninstallDisplayName=unis
LicenseFile={#LicenseFile}
WizardStyle=modern dynamic
SetupLogging=yes
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
ChangesEnvironment=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
#if FileExists(CompilerPath + "Languages\ChineseSimplified.isl")
Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"
#endif

[CustomMessages]
english.AddCliPath=Add unis CLI to current-user PATH (recommended for terminal use)
english.AdditionalTasks=Additional options:
#if FileExists(CompilerPath + "Languages\ChineseSimplified.isl")
chinesesimplified.AddCliPath=将 unis CLI 加入当前用户 PATH（方便在终端直接使用）
chinesesimplified.AdditionalTasks=附加选项：
#endif

[Tasks]
Name: "startmenu"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalTasks}"; Flags: checkedonce
Name: "addpath"; Description: "{cm:AddCliPath}"; GroupDescription: "{cm:AdditionalTasks}"; Flags: unchecked

[Files]
Source: "{#SourceExe}"; DestDir: "{app}"; DestName: "unis.exe"; Flags: ignoreversion
#if SourceShim != ""
Source: "{#SourceShim}"; DestDir: "{app}"; DestName: "unis.com"; Flags: ignoreversion
#endif
Source: "{#LicenseFile}"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{group}\unis"; Filename: "{app}\unis.exe"; Tasks: startmenu
Name: "{group}\Uninstall unis"; Filename: "{uninstallexe}"; Tasks: startmenu

; Clean unis-owned per-user data before Inno removes the program files and
; uninstall entry. Quarantine backups are preserved by the command.
[UninstallRun]
Filename: "{app}\unis.exe"; Parameters: "--uninstall --quiet"; Flags: runhidden; RunOnceId: "CleanUserData"

[Run]
Filename: "{app}\unis.exe"; Description: "{cm:LaunchProgram,unis}"; Flags: nowait postinstall skipifsilent runasoriginaluser
Filename: "{app}\unis.exe"; Flags: nowait runasoriginaluser; Check: ShouldLaunchSilent

[Code]
var
  PreviousExeBackup: string;

function HasCommandLineSwitch(const Switch: string): Boolean;
var
  Index: Integer;
begin
  Result := False;
  for Index := 1 to ParamCount do
    if CompareText(ParamStr(Index), Switch) = 0 then
    begin
      Result := True;
      Exit;
    end;
end;

function ShouldLaunchSilent(): Boolean;
begin
  Result := WizardSilent and HasCommandLineSwitch('/LAUNCH');
end;

procedure AddDirToUserPath(const Dir: string);
var
  CurrentPath: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', CurrentPath) then
    CurrentPath := '';
  if Pos(';' + LowerCase(Dir) + ';', ';' + LowerCase(CurrentPath) + ';') > 0 then
    Exit;
  if CurrentPath <> '' then
    CurrentPath := CurrentPath + ';' + Dir
  else
    CurrentPath := Dir;
  RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', CurrentPath);
end;

procedure RemoveDirFromUserPath(const Dir: string);
var
  CurrentPath, LowerDir, Segment, Updated: string;
  SemiPos: Integer;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', CurrentPath) then
    Exit;
  LowerDir := LowerCase(Dir);
  Updated := '';
  while CurrentPath <> '' do
  begin
    SemiPos := Pos(';', CurrentPath);
    if SemiPos > 0 then
    begin
      Segment := Copy(CurrentPath, 1, SemiPos - 1);
      Delete(CurrentPath, 1, SemiPos);
    end
    else
    begin
      Segment := CurrentPath;
      CurrentPath := '';
    end;
    if (Trim(Segment) <> '') and (LowerCase(Trim(Segment)) <> LowerDir) then
    begin
      if Updated <> '' then
        Updated := Updated + ';' + Segment
      else
        Updated := Segment;
    end;
  end;
  RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Updated);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  CurrentExe: string;
begin
  Result := '';
  CurrentExe := ExpandConstant('{app}\unis.exe');
  PreviousExeBackup := ExpandConstant('{app}\unis.exe.old');
  if FileExists(CurrentExe) then
  begin
    if FileExists(PreviousExeBackup) then
      DeleteFile(PreviousExeBackup);
    RenameFile(CurrentExe, PreviousExeBackup);
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if (PreviousExeBackup <> '') and FileExists(PreviousExeBackup) then
      DeleteFile(PreviousExeBackup);
    if WizardIsTaskSelected('addpath') then
      AddDirToUserPath(ExpandConstant('{app}'));
  end;
end;

procedure CancelButtonClick(CurPageID: Integer; var Cancel, Confirm: Boolean);
var
  CurrentExe: string;
begin
  if (PreviousExeBackup <> '') and FileExists(PreviousExeBackup) then
  begin
    CurrentExe := ExpandConstant('{app}\unis.exe');
    if not FileExists(CurrentExe) then
      RenameFile(PreviousExeBackup, CurrentExe);
  end;
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveDirFromUserPath(ExpandConstant('{app}'));
end;
