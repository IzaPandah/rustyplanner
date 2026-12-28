; Crea dist\RustyPlanner-Setup-<versione>.exe. Lo lancia build.ps1 dopo la compilazione.
#define Versione "0.1.1"
#ifndef Programmi
  #define Programmi "..\target\release"
#endif

[Setup]
AppId={{7B0E0B52-6C0D-4B0E-9C0B-3F1D5B8A2E41}
AppName=RustyPlanner
AppVersion={#Versione}
AppVerName=RustyPlanner {#Versione}
VersionInfoVersion={#Versione}
DefaultDirName={autopf}\RustyPlanner
DefaultGroupName=RustyPlanner
DisableProgramGroupPage=yes
DisableDirPage=no
; La riga di comando può installare senza amministratore (/CURRENTUSER), utile per le prove.
PrivilegesRequired=admin
PrivilegesRequiredOverridesAllowed=commandline
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
UninstallFilesDir={app}\uninstall
UninstallDisplayIcon={app}\planner.exe
SetupIconFile=planner.ico
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
; Si parte sempre dall'inglese; l'italiano si sceglie nella prima finestra.
ShowLanguageDialog=yes
LanguageDetectionMethod=none
UsePreviousLanguage=no
; Il planner alla chiusura si nasconde soltanto: ci pensa InUso, qui sotto.
CloseApplications=no
; Il planner che si aggiorna esce solo quando vede questo nome (update.rs).
SetupMutex=RustyPlanner-Setup
OutputDir=..\dist
OutputBaseFilename=RustyPlanner-Setup-{#Versione}

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"

[CustomMessages]
it.Aperto=Il planner in questa cartella è ancora aperto.%n%nTasto destro sulla sua icona accanto all'orologio, poi Esci. Se un'AI è collegata, chiudi anche il suo programma. Poi premi Riprova.
en.Aperto=The planner in this folder is still running.%n%nRight-click its icon next to the clock, then Exit. If an AI is connected, close its program too. Then click Retry.
it.Elimina=Vuoi eliminare anche i tuoi progetti, le impostazioni e i backup?%n%n%1%n%nCon Sì vengono eliminati per sempre. Con No restano in questa cartella.
en.Elimina=Do you also want to delete your projects, settings and backups?%n%n%1%n%nYes deletes them permanently. No keeps them in this folder.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Dirs]
; Il planner gira senza permessi di amministratore: può scrivere solo qui, non sui programmi.
Name: "{app}\data"; Permissions: users-modify; Flags: uninsneveruninstall; Check: not Vecchia

[InstallDelete]
; Nomi della 0.1.0. `dati` si toglie solo se è vuota: se contiene progetti si continua a usare quella.
Type: files; Name: "{app}\documenti\LEGGIMI.txt"
Type: files; Name: "{app}\documenti\licenza.txt"
Type: files; Name: "{app}\documenti\licenza-icone.txt"
Type: dirifempty; Name: "{app}\documenti"
Type: files; Name: "{app}\disinstalla\unins000.*"
Type: dirifempty; Name: "{app}\disinstalla"
Type: dirifempty; Name: "{app}\dati"

[Files]
Source: "{#Programmi}\planner.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Programmi}\planner-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "README.txt"; DestDir: "{app}\docs"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}\docs"; DestName: "license.txt"; Flags: ignoreversion
Source: "..\crates\app\ui\icons\LICENSE.txt"; DestDir: "{app}\docs"; DestName: "icons-license.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RustyPlanner"; Filename: "{app}\planner.exe"
Name: "{autodesktop}\RustyPlanner"; Filename: "{app}\planner.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\planner.exe"; Description: "{cm:LaunchProgram,RustyPlanner}"; Flags: nowait postinstall skipifsilent
Filename: "{app}\planner.exe"; Flags: nowait runasoriginaluser; Check: Riapri

[Code]
{ La cartella dei dati della 0.1.0 c'è ancora, quindi contiene qualcosa. }
function Vecchia(): Boolean;
begin
  Result := DirExists(ExpandConstant('{app}\dati'));
end;

{ Lanciato dal planner per aggiornarsi: alla fine lo riapre. }
function Riapri(): Boolean;
begin
  Result := ExpandConstant('{param:RIAPRI|0}') = '1';
end;

{ Un programma in esecuzione non si può aprire in scrittura. }
function Bloccato(F: String): Boolean;
var
  S: TFileStream;
begin
  Result := False;
  if not FileExists(F) then Exit;
  try
    S := TFileStream.Create(F, fmOpenReadWrite or fmShareExclusive);
    S.Free;
  except
    Result := True;
  end;
end;

{ Vero se è ancora aperto e l'utente rinuncia. Non si chiude nulla con la forza: potrebbe esserci testo non salvato. }
function InUso(): Boolean;
var
  I: Integer;
begin
  Result := False;
  { Il planner che ha lanciato l'aggiornamento si sta chiudendo: gli si lasciano fino a 10 secondi. }
  for I := 1 to 50 do
    if (not IsUninstaller) and Riapri() and (Bloccato(ExpandConstant('{app}\planner.exe')) or Bloccato(ExpandConstant('{app}\planner-mcp.exe'))) then Sleep(200);
  while Bloccato(ExpandConstant('{app}\planner.exe')) or Bloccato(ExpandConstant('{app}\planner-mcp.exe')) do
    if SuppressibleMsgBox(CustomMessage('Aperto'), mbError, MB_RETRYCANCEL, IDCANCEL) <> IDRETRY then begin
      Result := True;
      Exit;
    end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  Result := '';
  if InUso() then Result := CustomMessage('Aperto');
end;

function InitializeUninstall(): Boolean;
begin
  Result := not InUso();
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
var
  D, V: String;
begin
  if Step <> usPostUninstall then Exit;
  { «Apri il planner con Windows», solo se punta a questa copia. }
  if RegQueryStringValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'LocalPlanner', V) then
    if Pos(Lowercase(ExpandConstant('"{app}\planner.exe"')), Lowercase(V)) > 0 then
      RegDeleteValue(HKCU, 'Software\Microsoft\Windows\CurrentVersion\Run', 'LocalPlanner');
  D := ExpandConstant('{app}\data');
  if Vecchia() then D := ExpandConstant('{app}\dati');
  if not DirExists(D) then Exit;
  if FileExists(D + '\planner.db') then
    if SuppressibleMsgBox(FmtMessage(CustomMessage('Elimina'), [D]), mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) <> IDYES then Exit;
  { Solo file del planner: altro messo lì dall'utente resta. }
  DelTree(D + '\planner.db*', False, True, False);
  DelTree(D + '\impostazioni.*', False, True, False);
  DelTree(D + '\ultimo-workspace.txt', False, True, False);
  DelTree(D + '\settings.*', False, True, False);
  DelTree(D + '\last-workspace.txt', False, True, False);
  DelTree(D + '\backup\planner-*.db', False, True, False);
  RemoveDir(D + '\backup');
  RemoveDir(D);
  RemoveDir(ExpandConstant('{app}'));
end;
