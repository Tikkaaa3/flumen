; Built by scripts\build-installer.ps1, which passes AppVersion from
; crates\focus\Cargo.toml. scripts\check-installer.ps1 also passes AppId and
; AppName, so its test install never touches a real one.
#ifndef AppVersion
  #error Pass /DAppVersion=<version>, as scripts\build-installer.ps1 does
#endif
#ifndef AppId
  #define AppId "{{29982680-FA6D-4789-AB86-EAED3F94D1DE}"
#endif
#ifndef AppName
  #define AppName "Focus"
#endif

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
PrivilegesRequired=lowest
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayIcon={app}\focus.exe
OutputBaseFilename=Focus-{#AppVersion}-setup
SolidCompression=yes
WizardStyle=modern

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourcePath}..\target\release\focus.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\focus.exe"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\focus.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\focus.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[Code]
// Setup closes a running Focus through Restart Manager (CloseApplications),
// but Uninstall has no such option, so it asks Restart Manager itself. Focus
// quits on the WM_ENDSESSION this sends, even while hidden to the tray, and
// flushes its writer first.
function RmStartSession(out Session: Cardinal; Flags: Cardinal; Key: String): Cardinal;
  external 'RmStartSession@rstrtmgr.dll stdcall';
function RmRegisterResources(Session: Cardinal; FileCount: Cardinal; var FileNames: String;
  AppCount: Cardinal; Apps: Cardinal; ServiceCount: Cardinal; Services: Cardinal): Cardinal;
  external 'RmRegisterResources@rstrtmgr.dll stdcall';
function RmShutdown(Session: Cardinal; Flags: Cardinal; Callback: Cardinal): Cardinal;
  external 'RmShutdown@rstrtmgr.dll stdcall';
function RmEndSession(Session: Cardinal): Cardinal;
  external 'RmEndSession@rstrtmgr.dll stdcall';

// Restart Manager failed once, within 70 ms, right after an upgrade wrote a
// new exe, and never again in 39 tries, so a short retry rides out whatever
// briefly held it. Each failure goes to the uninstall log with its code.
function RmFailed(Call: String; Code: Cardinal): Boolean;
begin
  Result := Code <> 0;
  if Result then
    Log(Format('Restart Manager failed: %s returned %d', [Call, Code]));
end;

function TryCloseFocus(): Boolean;
var
  Session, Code: Cardinal;
  Exe: String;
begin
  Result := False;
  Code := RmStartSession(Session, 0, StringOfChar(' ', 64));
  if RmFailed('RmStartSession', Code) then
    Exit;
  try
    Exe := ExpandConstant('{app}\focus.exe');
    if RmFailed('RmRegisterResources', RmRegisterResources(Session, 1, Exe, 0, 0, 0, 0)) then
      Exit;
    Result := not RmFailed('RmShutdown', RmShutdown(Session, 0, 0));
  finally
    RmEndSession(Session);
  end;
end;

function CloseFocus(): Boolean;
var
  Attempt: Integer;
begin
  Result := TryCloseFocus();
  for Attempt := 2 to 3 do
    if not Result then
    begin
      Sleep(500);
      Result := TryCloseFocus();
    end;
end;

// After the "remove Focus?" prompt, so answering No leaves Focus running.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usAppMutexCheck) and not CloseFocus() then
  begin
    SuppressibleMsgBox('{#AppName} is still running. Quit it from its tray icon, then uninstall again.',
      mbError, MB_OK, IDOK);
    Abort;
  end;
end;
