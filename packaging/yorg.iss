; Installateur Windows de Yorg (Inno Setup 6).
; Compiler d'abord : cargo build --release, puis : iscc /DVersion=0.1.0 packaging\yorg.iss
; Le fichier produit arrive dans target\installateur.

#ifndef Version
  #define Version "0.0.0"
#endif

[Setup]
AppId={{8E3B2C5A-4F1D-4B7E-9C2A-59F0D1E6A7B3}
AppName=Yorg
AppVersion={#Version}
AppPublisher=Mcarre
DefaultDirName={localappdata}\Yorg
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir=..\target\installateur
OutputBaseFilename=yorg-{#Version}-windows-x64-setup
SetupIconFile=..\assets\logo\yorg.ico
UninstallDisplayIcon={app}\Yorg.exe
LicenseFile=..\LICENSE
Compression=lzma2
SolidCompression=yes
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[Files]
Source: "..\target\release\Yorg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\release\visualiseur.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\icones\LICENCE-lucide.txt"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Yorg"; Filename: "{app}\Yorg.exe"

[Run]
Filename: "{app}\Yorg.exe"; Description: "Lancer Yorg"; Flags: nowait postinstall skipifsilent