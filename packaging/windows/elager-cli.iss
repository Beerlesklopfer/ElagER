; SPDX-FileCopyrightText: 2026 ElageR contributors
; SPDX-License-Identifier: AGPL-3.0-only
;
; Inno Setup 6 script for the Windows installer of elager-cli, the ElageR
; workstation client. Installs per user (no admin rights) to
; %LOCALAPPDATA%\Programs\elager-cli, adds that folder to the user's PATH,
; registers elager:// links (HKCU\Software\Classes\elager -> elager-cli
; open-url) and, as a task, the daemon's autostart (HKCU\...\Run, value
; elager-cli -> elager-cli daemon), and starts the daemon at the end.
; The same entries are written by `elager-cli register-url` and
; `elager-cli autostart on`; uninstalling removes them.
;
; Build (from the repository root, see .github/workflows/release.yml):
; iscc /DAppVersion=0.2.1 [/DAppVersionNumeric=0.2.1.5 /DFileVersion=...] /DExe=C:\...\target\release\elager-cli.exe /DOutDir=C:\...\dist packaging\windows\elager-cli.iss
; AppVersion is the version of Cargo.toml. Relative paths are taken from the
; folder of this script, so pass Exe and OutDir as absolute paths.

#ifndef AppVersion
  #error AppVersion fehlt: iscc /DAppVersion=<version aus Cargo.toml> ...
#endif
#ifndef AppVersionNumeric
  #define AppVersionNumeric AppVersion
#endif
#ifndef FileVersion
  #define FileVersion AppVersion
#endif
#ifndef Exe
  #define Exe "..\..\target\release\elager-cli.exe"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist"
#endif

[Setup]
; fixed AppId (not the one of elager.iss): both can be installed side by side
AppId={{B3E4A0D2-7C51-4F0B-9E2D-1A6C8F3B5D47}
AppName=elager-cli
AppVersion={#AppVersion}
AppVerName=elager-cli {#AppVersion}
AppPublisher=ElageR contributors
AppPublisherURL=https://elager.bernau.family/
AppSupportURL=https://github.com/Beerlesklopfer/ElageR/issues
AppUpdatesURL=https://github.com/Beerlesklopfer/ElageR/releases
AppCopyright=(c) 2026 ElageR contributors
VersionInfoVersion={#AppVersionNumeric}
VersionInfoDescription=elager-cli Setup
; per user: the link handler, the autostart and the session are per user anyway
PrivilegesRequired=lowest
DefaultDirName={userpf}\elager-cli
DisableDirPage=auto
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\..\LICENSE
SetupIconFile=elager.ico
UninstallDisplayIcon={app}\elager-cli.exe
UninstallDisplayName=elager-cli {#AppVersion}
WizardStyle=modern
WizardImageFile=wizard-100.bmp,wizard-200.bmp
WizardSmallImageFile=wizard-small-100.bmp,wizard-small-200.bmp
OutputDir={#OutDir}
OutputBaseFilename=elager-cli-{#FileVersion}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
; a running daemon holds elager-cli.exe: closed through the Restart Manager
CloseApplications=force
RestartApplications=no
ChangesEnvironment=yes
ChangesAssociations=yes

[Languages]
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "pt"; MessagesFile: "compiler:Languages\Portuguese.isl"

[CustomMessages]
de.AutostartTask=elager-cli-Daemon bei jeder Anmeldung starten (Bibliothek abgleichen, Projekte aus dem Browser öffnen)
en.AutostartTask=Start the elager-cli daemon at every logon (library sync, open projects from the browser)
fr.AutostartTask=Démarrer le démon elager-cli à chaque ouverture de session
es.AutostartTask=Iniciar el demonio elager-cli en cada inicio de sesión
pt.AutostartTask=Iniciar o daemon elager-cli em cada início de sessão
de.StartDaemon=elager-cli-Daemon jetzt starten
en.StartDaemon=Start the elager-cli daemon now
fr.StartDaemon=Démarrer le démon elager-cli maintenant
es.StartDaemon=Iniciar ahora el demonio elager-cli
pt.StartDaemon=Iniciar agora o daemon elager-cli

[Tasks]
Name: "autostart"; Description: "{cm:AutostartTask}"

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\Changelog.md"; DestDir: "{app}"; Flags: ignoreversion

[Registry]
; elager:// links (the same as `elager-cli register-url`)
Root: HKCU; Subkey: "Software\Classes\elager"; ValueType: string; ValueName: ""; ValueData: "URL:ElageR-Link"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\elager"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\elager\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\elager-cli.exe"",0"
Root: HKCU; Subkey: "Software\Classes\elager\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\elager-cli.exe"" open-url -- ""%1"""
; autostart of the daemon (the same as `elager-cli autostart on`)
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "elager-cli"; ValueData: """{app}\elager-cli.exe"" daemon"; Flags: uninsdeletevalue; Tasks: autostart
; elager-cli in the user's PATH (for `elager-cli login` in a terminal)
Root: HKCU; Subkey: "Environment"; ValueType: expandsz; ValueName: "Path"; ValueData: "{olddata};{app}"; Check: NeedsAddPath(ExpandConstant('{app}'))

[Run]
; runhidden: no console window for the daemon
Filename: "{app}\elager-cli.exe"; Parameters: "daemon"; Description: "{cm:StartDaemon}"; Flags: nowait runhidden postinstall skipifsilent

[UninstallRun]
; the daemon of this user ends before its program is removed
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM elager-cli.exe"; Flags: runhidden; RunOnceId: "StopDaemon"

[Code]
function NeedsAddPath(Dir: string): Boolean;
var
  Path: string;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
  begin
    Result := True;
    exit;
  end;
  Result := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';') = 0;
end;

procedure RemoveFromPath(Dir: string);
var
  Path: string;
  P: Integer;
begin
  if not RegQueryStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path) then
    exit;
  P := Pos(';' + Uppercase(Dir) + ';', ';' + Uppercase(Path) + ';');
  if P = 0 then
    exit;
  // P points into ';' + Path: the entry starts at P - 1 in Path, a ';' before it (if any) goes with it
  if P > 1 then
    Delete(Path, P - 1, Length(Dir) + 1)
  else
    Delete(Path, 1, Length(Dir) + 1);
  RegWriteExpandStringValue(HKEY_CURRENT_USER, 'Environment', 'Path', Path);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RemoveFromPath(ExpandConstant('{app}'));
end;
