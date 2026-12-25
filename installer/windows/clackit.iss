; CLACKit Windows Installer (Inno Setup 6)
; Standalone per-user installation (no UAC prompt required)

#ifndef AppVersion
  #define AppVersion "1.1.2"
#endif

[Setup]
AppId={{8F4C7A2E-9D1B-4E63-A52C-7B3F1D8E4A91}
AppName=CLACKit
AppVersion={#AppVersion}
AppVerName=CLACKit {#AppVersion}
AppPublisher=Joshua Santillan
AppPublisherURL=https://github.com/jokwa135/clackit
AppSupportURL=https://github.com/jokwa135/clackit/issues
AppUpdatesURL=https://github.com/jokwa135/clackit/releases
DefaultDirName={localappdata}\Programs\CLACKit
DefaultGroupName=CLACKit
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=CLACKit-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\crates\clackit\assets\clackit.ico
UninstallDisplayIcon={app}\clackit.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=force
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
Name: "autostart"; Description: "Launch CLACKit automatically when Windows starts"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "..\..\target\release\clackit.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\CLACKit"; Filename: "{app}\clackit.exe"
Name: "{autodesktop}\CLACKit"; Filename: "{app}\clackit.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "CLACKit"; ValueData: """{app}\clackit.exe"" --tray"; Tasks: autostart

[Run]
Filename: "{app}\clackit.exe"; Description: "Launch CLACKit"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Close the running app first, or its files stay locked
Filename: "{app}\clackit.exe"; Parameters: "--quit"; Flags: runhidden; RunOnceId: "QuitCLACKit"

[Code]
// The app can add its own startup entry, so remove it no matter which options were picked at
// install, unless it belongs to another copy such as the portable one
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  RunKey, Command: String;
begin
  RunKey := 'Software\Microsoft\Windows\CurrentVersion\Run';
  if (CurUninstallStep = usPostUninstall) and RegQueryStringValue(HKEY_CURRENT_USER, RunKey, 'CLACKit', Command)
    and (Pos(Lowercase(ExpandConstant('{app}\')), Lowercase(Command)) > 0) then
    RegDeleteValue(HKEY_CURRENT_USER, RunKey, 'CLACKit');
end;
