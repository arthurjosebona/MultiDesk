; Instalador .exe do multidesk (Inno Setup 6).
;
; Build (a partir da raiz do repositório, após `cargo build --release`):
;   iscc /DAppVersion=0.2.0 /DRootDir=%CD% /Odist packaging\windows\multidesk.iss

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#ifndef RootDir
  #define RootDir "..\.."
#endif

#define AppName "multidesk"
#define AppExe "multidesk.exe"
#define GuiExe "multidesk-gui.exe"
#define AppUrl "https://github.com/arthurjosebona/MultiDesk"

[Setup]
AppId={{B6D15E97-6AA8-4D75-8E16-124D735F9510}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=multidesk contributors
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
VersionInfoVersion={#AppVersion}
VersionInfoDescription=Instalador do multidesk
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
LicenseFile={#RootDir}\LICENSE
SetupIconFile={#RootDir}\packaging\assets\multidesk.ico
UninstallDisplayIcon={app}\{#GuiExe}
OutputBaseFilename=multidesk-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=admin
ChangesEnvironment=yes

[Languages]
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "addtopath"; Description: "Adicionar o multidesk ao PATH do sistema"
Name: "firewall"; Description: "Liberar o multidesk no Firewall do Windows (necessário para parear e conectar)"
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#RootDir}\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RootDir}\target\release\{#GuiExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RootDir}\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RootDir}\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "{#RootDir}\CHANGELOG.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RootDir}\config\multidesk.example.toml"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
; Atalho principal: interface gráfica (configuração). "Iniciar/Parar em
; segundo plano" usam a CLI sem manter janela aberta.
Name: "{group}\multidesk"; Filename: "{app}\{#GuiExe}"; WorkingDir: "{app}"; Comment: "Painel do multidesk: host, cliente, monitores e logs"
Name: "{group}\multidesk - Iniciar em segundo plano"; Filename: "{app}\{#AppExe}"; Parameters: "start"; WorkingDir: "{app}"; IconFilename: "{app}\{#AppExe}"; Comment: "Roda o host ou o cliente configurado, sem janela"
Name: "{group}\multidesk - Parar segundo plano"; Filename: "{app}\{#AppExe}"; Parameters: "stop"; WorkingDir: "{app}"; IconFilename: "{app}\{#AppExe}"
Name: "{group}\multidesk - Dispositivos de áudio"; Filename: "{cmd}"; Parameters: "/k """"{app}\{#AppExe}"" devices"""; WorkingDir: "{app}"; IconFilename: "{app}\{#AppExe}"
Name: "{group}\Leia-me"; Filename: "{app}\README.md"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\multidesk"; Filename: "{app}\{#GuiExe}"; WorkingDir: "{app}"; Tasks: desktopicon

[Registry]
Root: HKLM; Subkey: "SYSTEM\CurrentControlSet\Control\Session Manager\Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Tasks: addtopath; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""multidesk"" dir=in action=allow program=""{app}\{#AppExe}"" enable=yes"; Flags: runhidden; Tasks: firewall; StatusMsg: "Configurando o Firewall do Windows..."
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall add rule name=""multidesk-gui"" dir=in action=allow program=""{app}\{#GuiExe}"" enable=yes"; Flags: runhidden; Tasks: firewall
Filename: "{app}\{#GuiExe}"; Description: "Abrir o multidesk"; Flags: nowait postinstall skipifsilent

[UninstallRun]
Filename: "{app}\{#AppExe}"; Parameters: "stop"; Flags: runhidden waituntilterminated; RunOnceId: "StopBackground"
Filename: "{app}\{#AppExe}"; Parameters: "autostart off"; Flags: runhidden waituntilterminated; RunOnceId: "RemoveAutostart"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""multidesk"" program=""{app}\{#AppExe}"""; Flags: runhidden; RunOnceId: "RemoveFirewallRule"
Filename: "{sys}\netsh.exe"; Parameters: "advfirewall firewall delete rule name=""multidesk-gui"" program=""{app}\{#GuiExe}"""; Flags: runhidden; RunOnceId: "RemoveGuiFirewallRule"

[Code]
const
  EnvKey = 'SYSTEM\CurrentControlSet\Control\Session Manager\Environment';

// Para o multidesk em segundo plano antes de substituir os executáveis.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Exe: string;
  Code: Integer;
begin
  Result := '';
  Exe := ExpandConstant('{app}\{#AppExe}');
  if FileExists(Exe) then
    Exec(Exe, 'stop', '', SW_HIDE, ewWaitUntilTerminated, Code);
end;

function NeedsAddPath(Dir: string): Boolean;
var
  Current: string;
begin
  if not RegQueryStringValue(HKLM, EnvKey, 'Path', Current) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Current) + ';') = 0;
end;

procedure RemoveFromPath(Dir: string);
var
  Current: string;
  P: Integer;
begin
  if not RegQueryStringValue(HKLM, EnvKey, 'Path', Current) then
    exit;
  P := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Current) + ';');
  if P = 0 then
    exit;
  if P = 1 then
    Delete(Current, 1, Length(Dir) + 1)
  else
    Delete(Current, P - 1, Length(Dir) + 1);
  RegWriteExpandStringValue(HKLM, EnvKey, 'Path', Current);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
