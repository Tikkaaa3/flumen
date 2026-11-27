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
; The ProgID behind Explorer's Open with entry for .pdf. scripts\check-installer.ps1
; passes one of its own, so its test install never touches a real one.
#ifndef PdfProgId
  #define PdfProgId "Focus.PDF"
#endif
; The ProgID behind Explorer's Open with entry for the images, Markdown, and text
; files Focus opens as notes. scripts\check-installer.ps1 passes one of its own too.
#ifndef FileProgId
  #define FileProgId "Focus.File"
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
SetupIconFile={#SourcePath}..\crates\focus\assets\focus.ico
OutputBaseFilename=Focus-{#AppVersion}-setup
SolidCompression=yes
WizardStyle=modern
; Explorer reads the Open with list again once setup or uninstall ends.
ChangesAssociations=yes
; Running programs, Explorer among them, read the user PATH again once setup or
; uninstall ends, so a new terminal finds the focus command.
ChangesEnvironment=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked
; On by default. A test install passes /MERGETASKS="!addtopath" so it never changes
; the real PATH.
Name: addtopath; Description: "Add the focus command to PATH, for AI apps with a terminal"

[Files]
Source: "{#SourcePath}..\target\release\focus.exe"; DestDir: "{app}"; Flags: ignoreversion
; The focus command, a console program, in its own folder so only it goes on PATH.
; The app beside it stays a window program.
Source: "{#SourcePath}..\target\release\focus-cli.exe"; DestDir: "{app}\bin"; DestName: "focus.exe"; Flags: ignoreversion
; The pinned PDFium that scripts\fetch-pdfium.ps1 fetched, and its licence notices.
Source: "{#SourcePath}..\target\pdfium\bin\pdfium.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourcePath}notices\pdfium\*"; DestDir: "{app}\notices\pdfium"; Flags: ignoreversion
; The cursors are drawn from Phosphor's icons.
Source: "{#SourcePath}notices\phosphor.txt"; DestDir: "{app}\notices"; Flags: ignoreversion

[InstallDelete]
; Local AI (MCP) is part of focus.exe now (`focus.exe --mcp`), and nothing is set up
; for it until the user connects an AI app in Settings. An earlier version shipped a
; separate focus-mcp.exe; an upgrade removes it, and Settings offers to update the
; apps that still point at it.
Type: files; Name: "{app}\focus-mcp.exe"

[Registry]
; Focus in Explorer's Open with list for .pdf, for the current user. It is never made
; the default PDF app: only OpenWithProgids names it, and the .pdf key's own default is
; left alone. Uninstall removes the value and the ProgID.
Root: HKA; Subkey: "Software\Classes\.pdf"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.pdf\OpenWithProgids"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: string; ValueName: "{#PdfProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}"; ValueType: string; ValueName: ""; ValueData: "PDF document in {#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}"; ValueType: string; ValueName: "FriendlyTypeName"; ValueData: "PDF document"
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\focus.exe,0"
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\focus.exe"" ""%1"""
; Focus in Explorer's Open with list for the images, Markdown, and text files it opens
; as notes, never as their default app. Uninstall removes the values and the ProgID.
Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.txt\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.png\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.jpg\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.jpeg\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.gif\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.webp\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\.bmp\OpenWithProgids"; ValueType: string; ValueName: "{#FileProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\{#FileProgId}"; ValueType: string; ValueName: ""; ValueData: "File in {#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#FileProgId}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\focus.exe,0"
Root: HKA; Subkey: "Software\Classes\{#FileProgId}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"
Root: HKA; Subkey: "Software\Classes\{#FileProgId}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\focus.exe"" ""%1"""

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
  Exe, McpExe, CommandExe: String;
begin
  Result := False;
  Code := RmStartSession(Session, 0, StringOfChar(' ', 64));
  if RmFailed('RmStartSession', Code) then
    Exit;
  try
    Exe := ExpandConstant('{app}\focus.exe');
    McpExe := ExpandConstant('{app}\focus-mcp.exe');
    CommandExe := ExpandConstant('{app}\bin\focus.exe');
    if RmFailed('RmRegisterResources(focus)', RmRegisterResources(Session, 1, Exe, 0, 0, 0, 0)) then
      Exit;
    if FileExists(McpExe) then
      RmRegisterResources(Session, 1, McpExe, 0, 0, 0, 0);
    // A focus command still running holds its file; it keeps nothing, so
    // ending it loses nothing.
    if FileExists(CommandExe) then
      RmRegisterResources(Session, 1, CommandExe, 0, 0, 0, 0);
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

// The focus command's folder on the per-user PATH (HKCU\Environment). Only
// that one entry is ever added or removed: every other entry, its order, and
// the value's REG_EXPAND_SZ type (which keeps %USERPROFILE% and the like
// working) stay as they were.
const
  EnvironmentKey = 'Environment';

function CommandDir(): String;
begin
  Result := ExpandConstant('{app}\bin');
end;

// An entry names Dir when it matches without case, quotes, or a trailing backslash.
function IsEntryFor(Entry, Dir: String): Boolean;
begin
  Entry := Trim(Entry);
  if (Length(Entry) >= 2) and (Entry[1] = '"') and (Entry[Length(Entry)] = '"') then
    Entry := Copy(Entry, 2, Length(Entry) - 2);
  Result := (Entry <> '') and
    (CompareText(RemoveBackslashUnlessRoot(Entry), RemoveBackslashUnlessRoot(Dir)) = 0);
end;

// Paths without the entries for Dir; Found says whether there were any.
function WithoutEntry(Paths, Dir: String; var Found: Boolean): String;
var
  Rest, Entry: String;
  P: Integer;
  First: Boolean;
begin
  Result := '';
  Found := False;
  First := True;
  Rest := Paths + ';';
  while Rest <> '' do
  begin
    P := Pos(';', Rest);
    Entry := Copy(Rest, 1, P - 1);
    Rest := Copy(Rest, P + 1, Length(Rest));
    if IsEntryFor(Entry, Dir) then
      Found := True
    else
    begin
      if First then
        Result := Entry
      else
        Result := Result + ';' + Entry;
      First := False;
    end;
  end;
end;

procedure AddToUserPath(Dir: String);
var
  Paths: String;
  Found: Boolean;
begin
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', Paths) then
  begin
    // A Path that is there but isn't text can't be read back, so writing
    // ours would replace it: leave it alone.
    if RegValueExists(HKCU, EnvironmentKey, 'Path') then
    begin
      Log('The user PATH is not text, so ' + Dir + ' was not added');
      Exit;
    end;
    Paths := '';
  end;
  WithoutEntry(Paths, Dir, Found);
  if Found then
    Exit;
  if (Paths <> '') and (Paths[Length(Paths)] <> ';') then
    Paths := Paths + ';';
  if not RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', Paths + Dir) then
    Log('Could not add ' + Dir + ' to the user PATH');
end;

procedure RemoveFromUserPath(Dir: String);
var
  Paths, Kept: String;
  Found: Boolean;
begin
  if not RegQueryStringValue(HKCU, EnvironmentKey, 'Path', Paths) then
    Exit;
  Kept := WithoutEntry(Paths, Dir, Found);
  if not Found then
    Exit;
  if Kept = '' then
    RegDeleteValue(HKCU, EnvironmentKey, 'Path')
  else if not RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', Kept) then
    Log('Could not remove ' + Dir + ' from the user PATH');
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssPostInstall then
  begin
    if WizardIsTaskSelected('addtopath') then
      AddToUserPath(CommandDir())
    else
      RemoveFromUserPath(CommandDir());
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
  if CurUninstallStep = usUninstall then
    RemoveFromUserPath(CommandDir());
end;
