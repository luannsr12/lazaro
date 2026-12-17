; Instalador do Lázaro (Inno Setup 6.3 ou mais novo).
; Não compile direto: use instalador\gerar.ps1, que compila o programa e passa a versão.

#ifndef Versao
  #error Use instalador\gerar.ps1
#endif

#define Nome "Lázaro"
#define Site "https://github.com/luannsr12/lazaro"

[Setup]
; O AppId identifica o programa nas atualizações. Não mude.
AppId={{1E33238B-58E2-4BC5-AC3C-D54891C89F3A}
AppName={#Nome}
AppVersion={#Versao}
AppVerName={#Nome} {#Versao}
AppPublisher=Luan Alves
AppPublisherURL={#Site}
AppSupportURL={#Site}/issues
AppUpdatesURL={#Site}/releases
VersionInfoVersion={#Versao}
; Pasta protegida de propósito: o Lázaro pede permissão de administrador, então o executável não
; pode ficar onde um programa comum conseguiria trocá-lo.
PrivilegesRequired=admin
DefaultDirName={autopf}\Lazaro
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
InfoBeforeFile=antes-de-instalar.txt
OutputDir={#Saida}
OutputBaseFilename=Lazaro-{#Versao}-instalador
SetupIconFile=..\recursos\lazaro.ico
UninstallDisplayIcon={app}\lazaro-gui.exe
UninstallDisplayName={#Nome}
WizardStyle=modern
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes

[Languages]
Name: "ptbr"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Origem}\lazaro-gui.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#Origem}\lazaro.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#Nome}"; Filename: "{app}\lazaro-gui.exe"
Name: "{autodesktop}\{#Nome}"; Filename: "{app}\lazaro-gui.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\lazaro-gui.exe"; Description: "{cm:LaunchProgram,{#Nome}}"; Flags: nowait postinstall skipifsilent
