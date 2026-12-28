; Crea dist\RustyPlanner-Setup-<versione>.exe. Lo lancia build.ps1 dopo la compilazione.
#define Versione "0.1.0"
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
UninstallFilesDir={app}\disinstalla
UninstallDisplayIcon={app}\planner.exe
SetupIconFile=planner.ico
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
ShowLanguageDialog=auto
; Il planner alla chiusura si nasconde soltanto: ci pensa InUso, qui sotto.
CloseApplications=no
OutputDir=..\dist
OutputBaseFilename=RustyPlanner-Setup-{#Versione}

[Languages]
Name: "it"; MessagesFile: "compiler:Languages\Italian.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[CustomMessages]
it.Aperto=Il planner in questa cartella è ancora aperto.%n%nTasto destro sulla sua icona accanto all'orologio, poi Esci. Se un'AI è collegata, chiudi anche il suo programma. Poi premi Riprova.
en.Aperto=The planner in this folder is still running.%n%nRight-click its icon next to the clock, then Quit. If an AI is connected, close its program too. Then click Retry.
it.Elimina=Vuoi eliminare anche i tuoi progetti, le impostazioni e i backup?%n%n%1%n%nCon Sì vengono eliminati per sempre. Con No restano in questa cartella.
en.Elimina=Do you also want to delete your projects, settings and backups?%n%n%1%n%nYes deletes them permanently. No keeps them in this folder.

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Dirs]
; Il planner gira senza permessi di amministratore: può scrivere solo qui, non sui programmi.
Name: "{app}\dati"; Permissions: users-modify; Flags: uninsneveruninstall

[Files]
Source: "{#Programmi}\planner.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Programmi}\planner-mcp.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "LEGGIMI.txt"; DestDir: "{app}\documenti"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}\documenti"; DestName: "licenza.txt"; Flags: ignoreversion
Source: "..\crates\app\ui\icons\LICENSE.txt"; DestDir: "{app}\documenti"; DestName: "licenza-icone.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\RustyPlanner"; Filename: "{app}\planner.exe"
Name: "{autodesktop}\RustyPlanner"; Filename: "{app}\planner.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\planner.exe"; Description: "{cm:LaunchProgram,RustyPlanner}"; Flags: nowait postinstall skipifsilent

[Code]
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
begin
  Result := False;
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
  D := ExpandConstant('{app}\dati');
  if not DirExists(D) then Exit;
  if FileExists(D + '\planner.db') then
    if SuppressibleMsgBox(FmtMessage(CustomMessage('Elimina'), [D]), mbConfirmation, MB_YESNO or MB_DEFBUTTON2, IDNO) <> IDYES then Exit;
  { Solo file del planner: altro messo lì dall'utente resta. }
  DelTree(D + '\planner.db*', False, True, False);
  DelTree(D + '\impostazioni.*', False, True, False);
  DelTree(D + '\ultimo-workspace.txt', False, True, False);
  DelTree(D + '\backup\planner-*.db', False, True, False);
  RemoveDir(D + '\backup');
  RemoveDir(D);
  RemoveDir(ExpandConstant('{app}'));
end;
