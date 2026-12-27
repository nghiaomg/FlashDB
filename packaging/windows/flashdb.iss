; The Windows setup program. It installs for the current user, so neither
; installing nor updating needs an administrator.
;   ISCC /DAppVersion=1.2.3 /DSourceDir=<folder> /O<output folder> flashdb.iss

[Setup]
AppId={{8F3B5A2E-6C1D-4E5B-9B7A-2D4F8C1E7A90}
AppName=FlashDB
AppVersion={#AppVersion}
AppPublisher=FlashDB
AppPublisherURL=https://github.com/nghiaomg/FlashDB
DefaultDirName={autopf}\FlashDB
PrivilegesRequired=lowest
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputBaseFilename=flashdb-windows-x64-setup
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
SetupIconFile=..\..\assets\icons\icon.ico
UninstallDisplayIcon={app}\icon.ico
CloseApplications=yes
RestartApplications=no

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\assets\icons\icon.ico"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\FlashDB"; Filename: "{app}\flashdb.exe"; IconFilename: "{app}\icon.ico"
Name: "{autodesktop}\FlashDB"; Filename: "{app}\flashdb.exe"; IconFilename: "{app}\icon.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\flashdb.exe"; Description: "{cm:LaunchProgram,FlashDB}"; Flags: nowait postinstall skipifsilent
; The app updates itself by running this silently: start it again.
Filename: "{app}\flashdb.exe"; Flags: nowait; Check: WizardSilent
