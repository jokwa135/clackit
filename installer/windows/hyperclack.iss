; HyperClack Windows Installer (Inno Setup 6)
; Standalone per-user installation (no UAC prompt required)

#ifndef AppVersion
  #define AppVersion "1.0.1"
#endif

[Setup]
AppId={{8F4C7A2E-9D1B-4E63-A52C-7B3F1D8E4A91}
AppName=HyperClack
AppVersion={#AppVersion}
AppVerName=HyperClack {#AppVersion}
AppPublisher=Joshua Santillan
AppPublisherURL=https://github.com/jokwa135/hyperclack
AppSupportURL=https://github.com/jokwa135/hyperclack/issues
AppUpdatesURL=https://github.com/jokwa135/hyperclack/releases
DefaultDirName={localappdata}\Programs\HyperClack
DefaultGroupName=HyperClack
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\..\dist
OutputBaseFilename=HyperClack-{#AppVersion}-windows-x64-setup
SetupIconFile=..\..\crates\hyperclack\assets\hyperclack.ico
UninstallDisplayIcon={app}\hyperclack.exe
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=force
RestartApplications=no

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a &desktop shortcut"; GroupDescription: "Additional shortcuts:"; Flags: unchecked
Name: "autostart"; Description: "Launch HyperClack automatically when Windows starts"; GroupDescription: "Startup:"; Flags: unchecked

[Files]
Source: "..\..\target\release\hyperclack.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\HyperClack"; Filename: "{app}\hyperclack.exe"
Name: "{autodesktop}\HyperClack"; Filename: "{app}\hyperclack.exe"; Tasks: desktopicon

[Registry]
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "HyperClack"; ValueData: """{app}\hyperclack.exe"""; Flags: uninsdeletevalue; Tasks: autostart

[Run]
Filename: "{app}\hyperclack.exe"; Description: "Launch HyperClack"; Flags: nowait postinstall skipifsilent
