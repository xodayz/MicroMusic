; Instalador de MicroMusic (Inno Setup 6). Se genera con instalador\crear.ps1.
; No pide permisos de administrador: se instala solo para el usuario actual.
#define Exe "..\target\release\micromusic.exe"
#ifndef Version
  #define Version "0.0.0"
#endif

[Setup]
AppId={{5E0B7C1B-8E0C-4B5B-9E53-0C6B3B1F7A21}
AppName=MicroMusic
AppVersion={#Version}
AppVerName=MicroMusic {#Version}
AppPublisher=MicroMusic
DefaultDirName={localappdata}\Programs\MicroMusic
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
OutputDir=..\target\instalador
OutputBaseFilename=MicroMusic-Instalador
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\micromusic.exe
UninstallDisplayName=MicroMusic
DisableWelcomePage=no
WizardStyle=modern
WizardSmallImageFile=..\assets\icon-128.png
WizardImageFile=portada.png
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes
VersionInfoVersion={#Version}

[Languages]
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"

[Messages]
es.WelcomeLabel1=Vamos a instalar MicroMusic
es.WelcomeLabel2=Se instalará [name/ver] y el reproductor oficial de Spotify, que se descarga de su web.%n%nTarda menos de un minuto. Necesitas internet y una cuenta Premium de Spotify o de YouTube Music.%n%nAl terminar, una guía te ayudará a conectar tu cuenta paso a paso.
es.FinishedLabel=MicroMusic ya está instalado. La primera vez que se abra te guiará para conectar tu cuenta de Spotify o de YouTube Music.

[Tasks]
Name: "escritorio"; Description: "Crear un icono en el escritorio"; GroupDescription: "Accesos directos:"

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\assets\fonts\OFL.txt"; DestDir: "{app}"; DestName: "Licencia fuente LT Saeada.txt"; Flags: ignoreversion

[Registry]
; Los enlaces micromusic:// los apunta la app al abrirse; aquí solo se borran al desinstalar.
Root: HKCU; Subkey: "Software\Classes\micromusic"; Flags: dontcreatekey uninsdeletekey

[Icons]
Name: "{autoprograms}\MicroMusic"; Filename: "{app}\micromusic.exe"
Name: "{autodesktop}\MicroMusic"; Filename: "{app}\micromusic.exe"; Tasks: escritorio

[Run]
; Si falla (sin internet), no pasa nada: la app lo vuelve a intentar al abrirse.
Filename: "{app}\micromusic.exe"; Parameters: "--instalar-reproductor"; StatusMsg: "Descargando el reproductor oficial de Spotify..."; Flags: runhidden waituntilterminated
Filename: "{app}\micromusic.exe"; Description: "Abrir MicroMusic"; Flags: nowait postinstall skipifsilent
; Actualización pedida desde la propia app: se vuelve a abrir sola.
Filename: "{app}\micromusic.exe"; Flags: nowait; Check: Reabrir

[Code]
function Reabrir: Boolean;
begin
  Result := WizardSilent and (ExpandConstant('{param:ABRIR|0}') = '1');
end;

{ Cierra solo el MicroMusic de esta carpeta (y su reproductor), primero por las buenas. }
procedure CloseApp;
var
  Code: Integer;
begin
  Exec(ExpandConstant('{sys}\WindowsPowerShell\v1.0\powershell.exe'),
    '-NoProfile -NonInteractive -Command "$p = Get-Process micromusic -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq ''' +
    ExpandConstant('{app}\micromusic.exe') + ''' }; if ($p) { $h = Get-CimInstance Win32_Process -Filter ''Name=''''soloist.exe'''''' | Where-Object { $p.Id -contains $_.ParentProcessId }; ' +
    '$p | ForEach-Object { [void]$_.CloseMainWindow() }; $p | Wait-Process -Timeout 5 -ErrorAction SilentlyContinue; ' +
    '$p | Where-Object { -not $_.HasExited } | Stop-Process -Force; $h | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue } }"',
    '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  CloseApp;
  Result := '';
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usUninstall then
    CloseApp;
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
    if DirExists(ExpandConstant('{userappdata}\MicroMusic')) then
      if MsgBox('¿Borrar también tus ajustes, tus sesiones y el reproductor descargado?' + #13#10#13#10 +
        'Pulsa «No» si piensas volver a instalar MicroMusic.', mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
        DelTree(ExpandConstant('{userappdata}\MicroMusic'), True, True, True);
end;
