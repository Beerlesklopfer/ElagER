; SPDX-FileCopyrightText: 2026 ElagER contributors
; SPDX-License-Identifier: AGPL-3.0-only
;
; Inno Setup 6 script for the Windows installer of ElagER.
; Build (from the repository root, see .github/workflows/release.yml):
; iscc /DAppVersion=0.1.0 [/DAppVersionNumeric=0.1.0.5 /DFileVersion=...] /DExe=C:\...\target\release\elager.exe /DOutDir=C:\...\dist packaging\windows\elager.iss
; Relative paths are taken from the folder of this script, so pass Exe and
; OutDir as absolute paths. Without them the defaults below apply.

#ifndef AppVersion
  #error AppVersion fehlt: iscc /DAppVersion=<version> ...
#endif
; Windows version info takes numbers only (0.2.0 or 0.2.0.<N>)
#ifndef AppVersionNumeric
  #define AppVersionNumeric AppVersion
#endif
; version for file names (no "+", GitHub turns it into ".")
#ifndef FileVersion
  #define FileVersion AppVersion
#endif
#ifndef Exe
  #define Exe "..\..\target\release\elager.exe"
#endif
#ifndef OutDir
  #define OutDir "..\..\dist"
#endif

[Setup]
; fixed AppId: upgrades replace the earlier installation
AppId={{6E0C8F4B-3B1D-4E58-9F2A-5C7D1E0A4B21}
AppName=ElagER
AppVersion={#AppVersion}
AppVerName=ElagER {#AppVersion}
AppPublisher=ElagER contributors
AppPublisherURL=https://elager.bernau.family/
AppSupportURL=https://github.com/Beerlesklopfer/ElageR/issues
AppUpdatesURL=https://github.com/Beerlesklopfer/ElageR/releases
AppCopyright=(c) 2026 ElagER contributors
VersionInfoVersion={#AppVersionNumeric}
VersionInfoDescription=ElagER Setup
DefaultDirName={autopf}\ElageR
DefaultGroupName=ElagER
DisableProgramGroupPage=yes
; per-user installation without admin rights possible, the dialog offers both
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
LicenseFile=..\..\LICENSE
SetupIconFile=elager.ico
UninstallDisplayIcon={app}\elager.exe
UninstallDisplayName=ElagER {#AppVersion}
WizardStyle=modern
WizardImageFile=wizard-100.bmp,wizard-200.bmp
WizardSmallImageFile=wizard-small-100.bmp,wizard-small-200.bmp
OutputDir={#OutDir}
OutputBaseFilename=elager-{#FileVersion}-windows-x86_64-setup
Compression=lzma2/max
SolidCompression=yes
CloseApplications=yes

[Languages]
Name: "de"; MessagesFile: "compiler:Languages\German.isl"
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "fr"; MessagesFile: "compiler:Languages\French.isl"
Name: "es"; MessagesFile: "compiler:Languages\Spanish.isl"
Name: "pt"; MessagesFile: "compiler:Languages\Portuguese.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#Exe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\README.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\Changelog.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\ElagER"; Filename: "{app}\elager.exe"; WorkingDir: "{app}"
Name: "{group}\{cm:UninstallProgram,ElagER}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\ElagER"; Filename: "{app}\elager.exe"; WorkingDir: "{app}"; Tasks: desktopicon
