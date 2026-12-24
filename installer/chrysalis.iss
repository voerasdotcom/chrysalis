; Built by .github/workflows/release.yml: iscc /DVersion=1.2.3 installer\chrysalis.iss
#ifndef Version
  #error Pass the version with /DVersion=
#endif

[Setup]
AppId={{6B0E2C57-6E0C-4B43-9C55-6C1C1B0B7A21}
AppName=Chrysalis
AppVersion={#Version}
AppPublisher=Chrysalis
; For the current user only, so neither setup nor updates need administrator rights.
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Chrysalis
DisableDirPage=yes
DisableProgramGroupPage=yes
MinVersion=10.0.22000
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
SetupIconFile=chrysalis.ico
UninstallDisplayIcon={app}\chrysalis.ico
OutputDir=..\dist
OutputBaseFilename=ChrysalisSetup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=force
RestartApplications=no

[Tasks]
Name: desktopicon; Description: "Create a desktop shortcut"

[Files]
Source: "..\target\release\chrysalis.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "chrysalis.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\fonts\OFL.txt"; DestDir: "{app}"; DestName: "Poppins-OFL.txt"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Chrysalis"; Filename: "{app}\chrysalis.exe"; IconFilename: "{app}\chrysalis.ico"
Name: "{userdesktop}\Chrysalis"; Filename: "{app}\chrysalis.exe"; IconFilename: "{app}\chrysalis.ico"; Tasks: desktopicon

[Registry]
; The app writes this value for "Start with Windows".
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "Chrysalis"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\chrysalis.exe"; Description: "Start Chrysalis"; Flags: nowait postinstall skipifsilent
; "Install now" in Settings passes /RELAUNCH=1.
Filename: "{app}\chrysalis.exe"; Flags: nowait; Check: Relaunch

[Code]
function Relaunch: Boolean;
begin
  Result := ExpandConstant('{param:RELAUNCH|0}') = '1';
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  { The updater starts this while Chrysalis is still closing. }
  if WizardSilent then Sleep(3000);
  Result := '';
end;
