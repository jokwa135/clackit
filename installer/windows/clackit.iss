; CLACKit Windows Installer (Inno Setup 6)
; Standalone per-user installation (no UAC prompt required)

#ifndef AppVersion
  #define AppVersion "1.1.0"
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

[Icons]
Name: "{autoprograms}\CLACKit"; Filename: "{app}\clackit.exe"
Name: "{autodesktop}\CLACKit"; Filename: "{app}\clackit.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "CLACKit"; ValueData: """{app}\clackit.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\clackit.exe"; Description: "Launch CLACKit"; Flags: nowait postinstall skipifsilent
