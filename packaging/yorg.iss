; Installateur Windows de Yorg (Inno Setup 6).
; Compiler d'abord : cargo build --release, puis : iscc /DVersion=0.1.0 packaging\yorg.iss
; Le fichier produit arrive dans target\installateur.
; Yorg le relance lui-meme pour se mettre a jour (/VERYSILENT /RELANCER=0 ou 1) : voir docs/mises-a-jour.md.
; Essais : /DEssai /DBinaires=<dossier> donne un autre identifiant, sans toucher au vrai Yorg.

#ifndef Version
  #define Version "0.0.0"
#endif
#ifndef Binaires
  #define Binaires "..\target\release"
#endif

[Setup]
#ifdef Essai
AppId={{5D0A9E11-77F3-4E0B-8B1C-0E55A1000001}
AppName=Yorg essai
#else
AppId={{8E3B2C5A-4F1D-4B7E-9C2A-59F0D1E6A7B3}
AppName=Yorg
#endif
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
; Yorg lance pendant une installation s'efface, et l'installateur le relance a la fin.
SetupMutex=Local\Yorg-installation
ChangesAssociations=yes

[Languages]
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"

[Files]
Source: "{#Binaires}\Yorg.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Binaires}\visualiseur.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\icones\LICENCE-*.txt"; DestDir: "{app}"; Flags: ignoreversion

#ifndef Essai
[Icons]
Name: "{userprograms}\Yorg"; Filename: "{app}\Yorg.exe"

[Registry]
; Yorg apparait dans « Ouvrir avec » et dans les applications par defaut ; Windows laisse le choix a l'utilisateur.
Root: HKCU; Subkey: "Software\Classes\Yorg.pdf"; ValueType: string; ValueData: "Document PDF"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Yorg.pdf\DefaultIcon"; ValueType: string; ValueData: "{app}\Yorg.exe,0"
Root: HKCU; Subkey: "Software\Classes\Yorg.pdf\shell\open\command"; ValueType: string; ValueData: """{app}\Yorg.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: string; ValueName: "Yorg.pdf"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\Yorg.epub"; ValueType: string; ValueData: "Livre EPUB"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Yorg.epub\DefaultIcon"; ValueType: string; ValueData: "{app}\Yorg.exe,0"
Root: HKCU; Subkey: "Software\Classes\Yorg.epub\shell\open\command"; ValueType: string; ValueData: """{app}\Yorg.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\.epub\OpenWithProgids"; ValueType: string; ValueName: "Yorg.epub"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Classes\Yorg.cbz"; ValueType: string; ValueData: "Bande dessinée CBZ"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\Yorg.cbz\DefaultIcon"; ValueType: string; ValueData: "{app}\Yorg.exe,0"
Root: HKCU; Subkey: "Software\Classes\Yorg.cbz\shell\open\command"; ValueType: string; ValueData: """{app}\Yorg.exe"" ""%1"""
Root: HKCU; Subkey: "Software\Classes\.cbz\OpenWithProgids"; ValueType: string; ValueName: "Yorg.cbz"; ValueData: ""; Flags: uninsdeletevalue
Root: HKCU; Subkey: "Software\Mcarre\Yorg"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Mcarre\Yorg\Capabilities"; ValueType: string; ValueName: "ApplicationName"; ValueData: "Yorg"
Root: HKCU; Subkey: "Software\Mcarre\Yorg\Capabilities"; ValueType: string; ValueName: "ApplicationDescription"; ValueData: "Lecteur de PDF, EPUB et CBZ"
Root: HKCU; Subkey: "Software\Mcarre\Yorg\Capabilities\FileAssociations"; ValueType: string; ValueName: ".pdf"; ValueData: "Yorg.pdf"
Root: HKCU; Subkey: "Software\Mcarre\Yorg\Capabilities\FileAssociations"; ValueType: string; ValueName: ".epub"; ValueData: "Yorg.epub"
Root: HKCU; Subkey: "Software\Mcarre\Yorg\Capabilities\FileAssociations"; ValueType: string; ValueName: ".cbz"; ValueData: "Yorg.cbz"
Root: HKCU; Subkey: "Software\RegisteredApplications"; ValueType: string; ValueName: "Yorg"; ValueData: "Software\Mcarre\Yorg\Capabilities"; Flags: uninsdeletevalue
#endif

[Run]
Filename: "{app}\Yorg.exe"; Parameters: "--apres-maj"; Description: "Lancer Yorg"; Flags: nowait postinstall skipifsilent
Filename: "{app}\Yorg.exe"; Parameters: "--apres-maj"; Flags: nowait; Check: Relancer

[Code]
function Relancer: Boolean;
var
  F: String;
begin
  F := ExpandConstant('{param:SIGNAL|{userappdata}\LecteurPDF\maj\relancer.txt}');
  Result := WizardSilent and ((ExpandConstant('{param:RELANCER|0}') = '1') or FileExists(F));
  if Result then
    DeleteFile(F);
end;

function Libre(F: String): Boolean;
var
  S: TFileStream;
begin
  Result := not FileExists(F);
  if not Result then
    try
      S := TFileStream.Create(F, fmOpenReadWrite or fmShareExclusive);
      S.Free;
      Result := True;
    except
    end;
end;

{ Mise a jour silencieuse : on attend que Yorg ait fini de se fermer. S'il reste ouvert, rien n'est
  touche et l'ancienne version reste en place ; Yorg reessaiera a sa prochaine fermeture. }
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  N: Integer;
begin
  Result := '';
  if not WizardSilent then
    Exit;
  N := 0;
  while not (Libre(ExpandConstant('{app}\Yorg.exe')) and Libre(ExpandConstant('{app}\visualiseur.exe'))) do
  begin
    N := N + 1;
    if N > 60 then
    begin
      Result := 'Yorg est encore ouvert.';
      Exit;
    end;
    Sleep(500);
  end;
end;

#ifndef Essai
{ Les notes, signatures et reglages ne partent que si on le demande. }
procedure CurUninstallStepChanged(Etape: TUninstallStep);
var
  D: String;
begin
  D := ExpandConstant('{userappdata}\LecteurPDF');
  if (Etape = usPostUninstall) and not UninstallSilent and DirExists(D) then
    if MsgBox('Supprimer aussi vos notes, surlignages, signatures et réglages de Yorg ?' + #13#10#13#10 + 'Vos fichiers PDF ne sont pas concernés. Dans le doute, répondez Non.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      DelTree(D, True, True, True);
end;
#endif
