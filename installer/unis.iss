; unis installer (Inno Setup 6.7.4 or later).
;
; Build through scripts\build-release.ps1. The default install is per-user
; (%LOCALAPPDATA%\Programs\unis) without elevation; the installer dialog also
; offers an all-users install. Silent install:
;   unis-<version>-x64-setup.exe /VERYSILENT /SUPPRESSMSGBOXES /NORESTART
; Add /LAUNCH to start unis after a silent install. Updates can add
; /NOREDIRECTIONGUARD as documented for Inno Setup 6.7.4+.

#if Ver < EncodeVer(6,7,4)
  #error Inno Setup 6.7.4 or later is required.
#endif

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef VersionInfoVersion
  #define VersionInfoVersion "0.0.0"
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
VersionInfoDescription=unis setup
DefaultDirName={autopf}\unis
DefaultGroupName=unis
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputDir=.
OutputBaseFilename=unis-{#AppVersion}-x64-setup
SetupIconFile=..\assets\unis.ico
UninstallDisplayIcon={app}\unis.exe
UninstallDisplayName=unis
LicenseFile={#LicenseFile}
WizardStyle=modern dynamic
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "startmenu"; Description: "Create a Start Menu shortcut"; GroupDescription: "Additional shortcuts:"; Flags: checkedonce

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
