; DualZoom — Trackpad pinch-to-zoom for your mouse
; Instalador por usuario sin permisos de Administrador (compatible con Winget).
; Compilar:
;   iscc /DMyAppVersion=1.0.0 /DMyArch=x64 /DMyExePath=..\target\x86_64-pc-windows-msvc\release\dualzoom.exe dualzoom.iss
;   iscc /DMyAppVersion=1.0.0 /DMyArch=arm64 /DMyExePath=..\target\aarch64-pc-windows-msvc\release\dualzoom.exe dualzoom.iss

#ifndef MyAppVersion
  #define MyAppVersion "1.1.0"
#endif

#ifndef MyNumericVersion
  #define MyNumericVersion "1.1.0.0"
#endif

#ifndef MyArch
  #define MyArch "x64"
#endif

#ifndef MyExePath
  #define MyExePath "..\target\release\dualzoom.exe"
#endif

[Setup]
AppId={{7E8A9B2F-3C41-4A9D-92B5-6D1F84A3C501}
AppName=DualZoom
AppVersion={#MyAppVersion}
AppVerName=DualZoom {#MyAppVersion}
AppPublisher=billorean
AppPublisherURL=https://github.com/billorean/DualZoom
AppSupportURL=https://github.com/billorean/DualZoom/issues
AppUpdatesURL=https://github.com/billorean/DualZoom/releases
AppComments=Trackpad pinch-to-zoom for your mouse
VersionInfoDescription=DualZoom Setup — Trackpad pinch-to-zoom for your mouse
VersionInfoProductName=DualZoom
VersionInfoVersion={#MyNumericVersion}

; Instalación estrictamente por usuario (sin UAC)
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\DualZoom
DefaultGroupName=DualZoom
DisableProgramGroupPage=yes
UsePreviousAppDir=yes

; Control de instancia única y cierre limpio al actualizar
AppMutex=Local\DualZoom_SingleInstance
CloseApplications=yes
RestartApplications=no

#if MyArch == "arm64"
ArchitecturesAllowed=arm64
ArchitecturesInstallIn64BitMode=arm64
#else
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
#endif

SetupIconFile=..\assets\icons\app.ico
UninstallDisplayIcon={app}\dualzoom.exe
UninstallDisplayName=DualZoom
LicenseFile=..\LICENSE
OutputDir=..\dist
OutputBaseFilename=DualZoom-{#MyAppVersion}-{#MyArch}-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
Name: "spanish"; MessagesFile: "compiler:Languages\Spanish.isl"

[CustomMessages]
english.AutostartTask=Start DualZoom automatically with Windows
spanish.AutostartTask=Iniciar DualZoom automáticamente con Windows
english.LaunchAfterInstall=Launch DualZoom now
spanish.LaunchAfterInstall=Iniciar DualZoom ahora
english.RemoveConfigPrompt=Do you also want to remove your configuration file (%APPDATA%\DualZoom\config.ini)?
spanish.RemoveConfigPrompt=¿Deseas eliminar también tu archivo de configuración (%APPDATA%\DualZoom\config.ini)?

[Tasks]
Name: "autostart"; Description: "{cm:AutostartTask}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#MyExePath}"; DestDir: "{app}"; DestName: "dualzoom.exe"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.es.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\DualZoom"; Filename: "{app}\dualzoom.exe"; Comment: "Trackpad pinch-to-zoom for your mouse"

[Registry]
; Si el usuario marca la tarea opcional, crea el valor de autoinicio con --minimized.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "DualZoom"; ValueData: """{app}\dualzoom.exe"" --minimized"; Tasks: autostart; Flags: uninsdeletevalue
; Garantiza que al desinstalar se borre siempre la entrada de autoinicio incluso si se activó desde la bandeja.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: none; ValueName: "DualZoom"; Flags: dontcreatekey uninsdeletevalue

[Run]
Filename: "{app}\dualzoom.exe"; Parameters: "--minimized"; Description: "{cm:LaunchAfterInstall}"; Flags: nowait postinstall skipifsilent

[Code]
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ConfigDir: String;
begin
  if (CurUninstallStep = usPostUninstall) and (not UninstallSilent) then
  begin
    ConfigDir := ExpandConstant('{userappdata}\DualZoom');
    if DirExists(ConfigDir) then
    begin
      if MsgBox(ExpandConstant('{cm:RemoveConfigPrompt}'), mbConfirmation, MB_YESNO or MB_DEFBUTTON2) = IDYES then
      begin
        DelTree(ConfigDir, True, True, True);
      end;
    end;
  end;
end;
