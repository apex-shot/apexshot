; Windows installer for ApexShot, built by scripts/package-windows.sh.
;
; The caller passes the staged app tree, the version, and the output folder as
; /D defines so this file carries no absolute paths and works from a checkout,
; a CI runner, and a release machine alike.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

#ifndef SourceDir
  #define SourceDir "..\..\dist\windows\ApexShot"
#endif

#ifndef OutputDir
  #define OutputDir "..\..\dist\windows"
#endif

#ifndef IconFile
  #define IconFile "apexshot.ico"
#endif

#define AppName "ApexShot"
#define AppPublisher "ApexShot"
#define AppUrl "https://apexshot.org"
#define AppIssuesUrl "https://github.com/apex-shot/apexshot/issues"
#define AppReleasesUrl "https://github.com/apex-shot/apexshot/releases"
#define AppGuid "7E3C8F1B-2B4A-4E4C-9C1E-6A5D24A3F9B7"

[Setup]
; A fixed AppId keeps an upgrade in place instead of stacking a second install.
; `{{` is a literal brace, so the closing one must be spelled out: without it
; the uninstall key loses its `}` and no longer matches the one InitializeSetup
; looks for, which turns every upgrade into a second install.
AppId={{{#AppGuid}}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppUrl}
AppSupportURL={#AppIssuesUrl}
AppUpdatesURL={#AppReleasesUrl}
; The first page of the wizard is the licence, the way a Windows installer for
; GPL software opens.
LicenseFile=..\..\LICENSE
VersionInfoDescription={#AppName} Setup
VersionInfoProductName={#AppName}
; Per-user, like any other Windows app: no elevation prompt, and the uninstall
; entry lands in the user's own Add/Remove Programs.
DefaultDirName={localappdata}\Programs\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
OutputDir={#OutputDir}
OutputBaseFilename={#AppName}-{#AppVersion}-setup
SetupIconFile={#IconFile}
UninstallDisplayIcon={app}\bin\apexshot-capture.exe
UninstallDisplayName={#AppName} {#AppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Ask a running copy to close so no DLL is replaced under it. The tray shell
; holds the hotkeys; Restart Manager finds it through its windows. No AppMutex:
; its check runs before Restart Manager and stops the upgrade with a "close
; ApexShot first" prompt, which a silent install answers with Cancel.
CloseApplications=yes
RestartApplications=no
MinVersion=10.0

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#SourceDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\{#AppName}"; Filename: "{app}\bin\apexshot-settings.exe"; WorkingDir: "{app}\bin"; IconFilename: "{app}\bin\apexshot-capture.exe"; Comment: "ApexShot settings - the tray icon starts a capture"
Name: "{group}\{cm:UninstallProgram,{#AppName}}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\bin\apexshot-settings.exe"; WorkingDir: "{app}\bin"; IconFilename: "{app}\bin\apexshot-capture.exe"; Tasks: desktopicon

[Registry]
; Register apexshot:// for the signed-in user, matching the per-user install.
; The Studio page opens this link after a purchase or recovery so the app can
; activate the device-bound licence without a file to download and import.
Root: HKCU; Subkey: "Software\Classes\apexshot"; ValueType: string; ValueName: ""; ValueData: "URL:ApexShot"; Flags: uninsdeletekey
Root: HKCU; Subkey: "Software\Classes\apexshot"; ValueType: string; ValueName: "URL Protocol"; ValueData: ""
Root: HKCU; Subkey: "Software\Classes\apexshot\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: """{app}\bin\apexshot-capture.exe"",0"
Root: HKCU; Subkey: "Software\Classes\apexshot\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\bin\apexshot-settings.exe"" ""%1"""
; Start at login is on for a fresh install, matching the Linux packages. An
; upgrade leaves the user's choice alone.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "ApexShot"; ValueData: """{app}\bin\apexshot-capture.exe"" --background"; Flags: uninsdeletevalue; Check: not IsUpgrade

[INI]
; Both settings readers use this marker before the first settings save.
Filename: "{userappdata}\apexshot\print-screen-default.ini"; Section: "Shortcuts"; Key: "PrintScreen"; String: "1"; Check: UsesNewShortcuts

[Dirs]
Name: "{userappdata}\apexshot"; Check: UsesNewShortcuts

[UninstallDelete]
Type: files; Name: "{userappdata}\apexshot\print-screen-default.ini"

[Run]
; Run the bundled ffmpeg once, hidden, and wait for it before anything starts.
; The first run of a freshly written ffmpeg and its libraries is slow while the
; system scans them; doing it here means the tray shell's recording check finds
; a warm ffmpeg instead of timing out and reporting recording as unsupported.
Filename: "{app}\bin\ffmpeg.exe"; Parameters: "-hide_banner -devices"; WorkingDir: "{app}\bin"; Flags: runhidden waituntilterminated; StatusMsg: "Preparing screen recording..."
; The settings binary owns the first-run flow and hands over to the tray shell
; when setup finishes, so it is the right entry point for a fresh install.
Filename: "{app}\bin\apexshot-settings.exe"; Description: "{cm:LaunchProgram,{#StringChange(AppName, '&', '&&')}}"; Flags: nowait postinstall skipifsilent; Check: not IsUpgrade
; An upgrade closed the tray shell to replace its files. Start it again in the
; background, silent or not, so the hotkeys come back without the user opening
; Settings; onboarding already ran on the first install.
Filename: "{app}\bin\apexshot-capture.exe"; Parameters: "--background"; WorkingDir: "{app}\bin"; Flags: nowait; Check: IsUpgrade

[Code]
var
  Upgrading: Boolean;

// Read before the files are copied: the uninstall key the previous install
// left behind is what tells an upgrade from a fresh install.
// Releases up to 0.3.0 registered under an AppId missing its closing brace,
// so their key is `{GUID_is1`; it still marks an existing install.
function InitializeSetup(): Boolean;
begin
  Upgrading := RegKeyExists(HKA,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{' + '{#AppGuid}' + '}_is1')
    or RegKeyExists(HKA,
    'Software\Microsoft\Windows\CurrentVersion\Uninstall\{' + '{#AppGuid}' + '_is1');
  Result := True;
end;

function IsUpgrade(): Boolean;
begin
  Result := Upgrading;
end;

function UsesNewShortcuts(): Boolean;
begin
  Result := not Upgrading
    and not FileExists(ExpandConstant('{userappdata}\apexshot\config.yml'))
    and not FileExists(ExpandConstant('{userappdata}\apexshot\settings.json'));
end;

// The licence was accepted and the tasks chosen on the first install; an
// upgrade reuses the previous task choices instead of asking again.
function ShouldSkipPage(PageID: Integer): Boolean;
begin
  Result := Upgrading and ((PageID = wpLicense) or (PageID = wpSelectTasks));
end;

// Settings can add the login entry on any version, so remove it on uninstall
// whatever wrote it; otherwise Windows keeps launching a missing program.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if CurUninstallStep = usPostUninstall then
    RegDeleteValue(HKEY_CURRENT_USER, 'Software\Microsoft\Windows\CurrentVersion\Run', 'ApexShot');
end;
