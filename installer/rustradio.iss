; Inno Setup script for the Windows x64 build.
; Compiled in CI with ISCC.exe after `cargo build --release`.
; Branding mirrors the original Mineradio 2.2.0 release.

#define AppName "Mineradio"
#define AppVersion "2.2.0"
#define AppPublisher "RustRadio contributors"
#define AppExe "mineradio.exe"

[Setup]
AppId={{7C2F9A1E-5B3D-4E8F-9A6C-D4A0B7E2C915}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL=https://github.com/md-mingdai/RustRadio
AppSupportURL=https://github.com/md-mingdai/RustRadio
DefaultDirName={autopf}\Mineradio
DefaultGroupName=Mineradio
UninstallDisplayIcon={app}\{#AppExe}
OutputDir=..\dist
OutputBaseFilename=RustRadio-windows-x64-setup
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequiredOverridesAllowed=dialog
DisableProgramGroupPage=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\mr-shot.exe"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\NOTICE.md"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{group}\Mineradio"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\Mineradio"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,Mineradio}"; Flags: nowait postinstall skipifsilent
