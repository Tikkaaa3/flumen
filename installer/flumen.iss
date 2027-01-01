; Built by scripts\build-installer.ps1, which passes AppVersion from
; crates\flumen\Cargo.toml. scripts\check-installer.ps1 also passes AppId and
; AppName, so its test install never touches a real one.
;
; The app was Focus before it was renamed. The AppId is Focus's, so this setup
; upgrades an installed Focus: it installs into the Flumen folder, then removes
; the Focus install with its own uninstaller (see PrepareToInstall). The data
; folder is never touched here; the app moves %APPDATA%\Focus on its first start.
#ifndef AppVersion
  #error Pass /DAppVersion=<version>, as scripts\build-installer.ps1 does
#endif
#ifndef AppId
  #define AppId "{{29982680-FA6D-4789-AB86-EAED3F94D1DE}"
#endif
#ifndef AppName
  #define AppName "Flumen"
#endif
; The ProgID behind Explorer's Open with entry for .pdf. scripts\check-installer.ps1
; passes one of its own, so its test install never touches a real one.
#ifndef PdfProgId
  #define PdfProgId "Flumen.PDF"
#endif
; The ProgID behind Explorer's Open with entry for the images, Markdown, and text
; files Flumen opens as notes. scripts\check-installer.ps1 passes one of its own too.
#ifndef FileProgId
  #define FileProgId "Flumen.File"
#endif
; The ProgIDs an installed Focus registered, which setup takes out. The check
; passes its own here as well, so it never removes a real one.
#ifndef LegacyPdfProgId
  #define LegacyPdfProgId "Focus.PDF"
#endif
#ifndef LegacyFileProgId
  #define LegacyFileProgId "Focus.File"
#endif
; The class a click on a notification calls, which the app registers before
; Windows 11 (crates\flumen\src\platform\windows\toast_click.rs). scripts\check-installer.ps1
; passes one of its own, so its uninstall never removes a real one.
#ifndef ToastClass
  #define ToastClass "{{7E0B9F5C-3C1A-4D0E-9A56-52D1F8C4B7A3}"
#endif

[Setup]
AppId={#AppId}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher=Tikkaaa3
AppPublisherURL=https://flumennote.app
AppSupportURL=https://github.com/Tikkaaa3/flumen/issues
AppUpdatesURL=https://github.com/Tikkaaa3/flumen/releases
AppCopyright=Copyright 2026 Tikkaaa3
VersionInfoVersion={#AppVersion}
VersionInfoCompany=Tikkaaa3
VersionInfoCopyright=Copyright 2026 Tikkaaa3
VersionInfoDescription={#AppName} Setup
VersionInfoProductName={#AppName}
; The terms for official builds, on a page the user accepts before installing.
; A /SILENT or /VERYSILENT install accepts them without the page.
LicenseFile={#SourcePath}..\LICENSE-BINARY.txt
PrivilegesRequired=lowest
; Windows 10 version 1903. On an older Windows setup says so and installs nothing.
MinVersion=10.0.18362
; An update stays in the folder the user picked for Flumen (see DefaultDir). An
; installed Focus sits in Programs\Focus, and Flumen goes to its own folder, which
; is why setup doesn't take the previous folder by itself.
DefaultDirName={code:DefaultDir}
UsePreviousAppDir=no
DisableProgramGroupPage=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayIcon={app}\flumen.exe
SetupIconFile={#SourcePath}..\crates\flumen\assets\flumen.ico
OutputBaseFilename=Flumen-{#AppVersion}-setup
SolidCompression=yes
WizardStyle=modern
; Explorer reads the Open with list again once setup or uninstall ends.
ChangesAssociations=yes
; Running programs, Explorer among them, read the user PATH again once uninstall
; has taken the flumen command's folder off it. Setup itself never adds it: the
; app does, when the user connects an AI app that uses the command.
ChangesEnvironment=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "{#SourcePath}..\target\release\flumen.exe"; DestDir: "{app}"; Flags: ignoreversion; BeforeInstall: WaitWhileHeld(ExpandConstant('{app}'))
; The flumen command, a console program, in its own folder so only it goes on PATH.
; The app beside it stays a window program.
Source: "{#SourcePath}..\target\release\flumen-cli.exe"; DestDir: "{app}\bin"; DestName: "flumen.exe"; Flags: ignoreversion; BeforeInstall: WaitWhileHeld(ExpandConstant('{app}'))
; The pinned PDFium that scripts\fetch-pdfium.ps1 fetched, and its licence notices.
Source: "{#SourcePath}..\target\pdfium\bin\pdfium.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourcePath}notices\pdfium\*"; DestDir: "{app}\notices\pdfium"; Flags: ignoreversion
; The cursors are drawn from Phosphor's icons.
Source: "{#SourcePath}notices\phosphor.txt"; DestDir: "{app}\notices"; Flags: ignoreversion
; The terms for official builds, the skill templates' MIT licence, and the
; notices of the Rust libraries, which scripts\third-party-notices.ps1 writes.
Source: "{#SourcePath}..\LICENSE-BINARY.txt"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "{#SourcePath}..\crates\flumen\skill\LICENSE"; DestDir: "{app}\notices"; DestName: "skill-templates-MIT.txt"; Flags: ignoreversion
Source: "{#SourcePath}..\target\THIRD-PARTY-NOTICES.html"; DestDir: "{app}\notices"; Flags: ignoreversion

[Registry]
; What an installed Focus registered for Open with. Its uninstaller takes these out
; when it runs (PrepareToInstall), and these lines make sure an older one did.
Root: HKA; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyPdfProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\{#LegacyPdfProgId}"; ValueType: none; Flags: deletekey
Root: HKA; Subkey: "Software\Classes\.md\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.markdown\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.txt\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.png\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.jpg\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.jpeg\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.gif\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.webp\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\.bmp\OpenWithProgids"; ValueType: none; ValueName: "{#LegacyFileProgId}"; Flags: deletevalue
Root: HKA; Subkey: "Software\Classes\{#LegacyFileProgId}"; ValueType: none; Flags: deletekey
; Flumen in Explorer's Open with list for .pdf, for the current user. It is never made
; the default PDF app: only OpenWithProgids names it, and the .pdf key's own default is
; left alone. Uninstall removes the value and the ProgID.
Root: HKA; Subkey: "Software\Classes\.pdf"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.pdf\OpenWithProgids"; Flags: uninsdeletekeyifempty
Root: HKA; Subkey: "Software\Classes\.pdf\OpenWithProgids"; ValueType: string; ValueName: "{#PdfProgId}"; ValueData: ""; Flags: uninsdeletevalue
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}"; ValueType: string; ValueName: ""; ValueData: "PDF document in {#AppName}"; Flags: uninsdeletekey
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}"; ValueType: string; ValueName: "FriendlyTypeName"; ValueData: "PDF document"
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\flumen.exe,0"
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"
Root: HKA; Subkey: "Software\Classes\{#PdfProgId}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\flumen.exe"" ""%1"""
; Flumen in Explorer's Open with list for the images, Markdown, and text files it opens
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
Root: HKA; Subkey: "Software\Classes\{#FileProgId}\DefaultIcon"; ValueType: string; ValueName: ""; ValueData: "{app}\flumen.exe,0"
Root: HKA; Subkey: "Software\Classes\{#FileProgId}\shell\open"; ValueType: string; ValueName: "FriendlyAppName"; ValueData: "{#AppName}"
Root: HKA; Subkey: "Software\Classes\{#FileProgId}\shell\open\command"; ValueType: string; ValueName: ""; ValueData: """{app}\flumen.exe"" ""%1"""
; The app registers this one itself; setup only removes it.
Root: HKA; Subkey: "Software\Classes\CLSID\{#ToastClass}"; ValueType: none; Flags: uninsdeletekey dontcreatekey

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\flumen.exe"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\flumen.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\flumen.exe"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[Code]
// Setup closes a running Flumen through Restart Manager (CloseApplications),
// but Uninstall has no such option, so it asks Restart Manager itself. Flumen
// quits on the WM_ENDSESSION this sends, even while hidden to the tray, and
// flushes its writer first.
function RmStartSession(out Session: Cardinal; Flags: Cardinal; Key: String): Cardinal;
  external 'RmStartSession@rstrtmgr.dll stdcall';
function RmRegisterResources(Session: Cardinal; FileCount: Cardinal; var FileNames: String;
  AppCount: Cardinal; Apps: Cardinal; ServiceCount: Cardinal; Services: Cardinal): Cardinal;
  external 'RmRegisterResources@rstrtmgr.dll stdcall';
function RmGetList(Session: Cardinal; out Needed: Cardinal; var Count: Cardinal; Apps: Cardinal;
  out Reasons: Cardinal): Cardinal;
  external 'RmGetList@rstrtmgr.dll stdcall';
function RmShutdown(Session: Cardinal; Flags: Cardinal; Callback: Cardinal): Cardinal;
  external 'RmShutdown@rstrtmgr.dll stdcall';
function RmEndSession(Session: Cardinal): Cardinal;
  external 'RmEndSession@rstrtmgr.dll stdcall';
function GetTickCount(): Cardinal;
  external 'GetTickCount@kernel32.dll stdcall';

// Restart Manager failed once, within 70 ms, right after an upgrade wrote a
// new exe, and never again in 39 tries, so a short retry rides out whatever
// briefly held it. Each failure goes to the uninstall log with its code.
function RmFailed(Call: String; Code: Cardinal): Boolean;
begin
  Result := Code <> 0;
  if Result then
    Log(Format('Restart Manager failed: %s returned %d', [Call, Code]));
end;

// Names to Session the programs of the install in Dir: the app, and the command
// in its bin folder, under Flumen's names and an installed Focus's (focus.exe,
// its command, and the focus-mcp.exe bridge of older versions). Found says how
// many are there.
function RegisterPrograms(Session: Cardinal; Dir: String; out Found: Integer): Boolean;
var
  Names: TArrayOfString;
  Exe: String;
  I: Integer;
begin
  Result := False;
  Found := 0;
  SetArrayLength(Names, 5);
  Names[0] := 'flumen.exe';
  Names[1] := 'bin\flumen.exe';
  Names[2] := 'focus.exe';
  Names[3] := 'bin\focus.exe';
  Names[4] := 'focus-mcp.exe';
  for I := 0 to GetArrayLength(Names) - 1 do
  begin
    Exe := AddBackslash(Dir) + Names[I];
    if FileExists(Exe) then
    begin
      if RmFailed('RmRegisterResources(' + Names[I] + ')', RmRegisterResources(Session, 1, Exe, 0, 0, 0, 0)) then
        Exit;
      Found := Found + 1;
    end;
  end;
  Result := True;
end;

// Whether a program that setup may not close has one of Dir's programs open. A
// service of Windows does for some seconds after a new exe first runs, to inspect
// it, and while it does no exe can be replaced and Restart Manager closes nothing.
function IsHeldIn(Dir: String): Boolean;
var
  Session, Needed, Count, Reasons: Cardinal;
  Found: Integer;
begin
  Result := False;
  if RmFailed('RmStartSession', RmStartSession(Session, 0, StringOfChar(' ', 64))) then
    Exit;
  try
    if RegisterPrograms(Session, Dir, Found) and (Found > 0) then
    begin
      // With no room for the list it only says how long it is, and the reasons.
      Count := 0;
      Reasons := 0;
      RmGetList(Session, Needed, Count, 0, Reasons);
      // RmRebootReasonPermissionDenied
      Result := (Reasons and 1) <> 0;
    end;
  finally
    RmEndSession(Session);
  end;
end;

// Waits until no such program has Dir's programs open, 30 seconds at most in one
// run of setup or uninstall. After that it goes on as if it hadn't waited.
var
  HeldFor: Integer;

procedure WaitWhileHeld(Dir: String);
var
  Before: Integer;
  Start: Cardinal;
begin
  Before := HeldFor;
  Start := GetTickCount;
  while (HeldFor < 30000) and IsHeldIn(Dir) do
  begin
    if HeldFor = Before then
      Log('A program that setup can''t close has Flumen''s file open. Waiting for it.');
    Sleep(250);
    HeldFor := Before + Integer(GetTickCount - Start);
  end;
  if HeldFor > Before then
    Log(Format('Waited %d ms for the file.', [HeldFor - Before]));
end;

// Asks the programs of the install in Dir to quit. A command still running holds
// its file; it keeps nothing, so ending it loses nothing.
function TryCloseIn(Dir: String): Boolean;
var
  Session: Cardinal;
  Found: Integer;
begin
  Result := False;
  if RmFailed('RmStartSession', RmStartSession(Session, 0, StringOfChar(' ', 64))) then
    Exit;
  try
    if not RegisterPrograms(Session, Dir, Found) then
      Exit;
    if Found = 0 then
      Result := True
    else
      Result := not RmFailed('RmShutdown', RmShutdown(Session, 0, 0));
  finally
    RmEndSession(Session);
  end;
end;

function CloseIn(Dir: String): Boolean;
var
  Attempt: Integer;
begin
  WaitWhileHeld(Dir);
  Result := TryCloseIn(Dir);
  for Attempt := 2 to 3 do
    if not Result then
    begin
      Sleep(500);
      Result := TryCloseIn(Dir);
    end;
end;

// The flumen command's folder on the per-user PATH (HKCU\Environment). The app
// adds it when the user connects an AI app that uses the command
// (crates/flumen/src/platform/windows/path_env.rs, with the same rules); setup never
// adds it, and an upgrade leaves it as it is. Uninstall removes only that one
// entry: every other entry, its order, and the value's type stay as they were. REG_EXPAND_SZ keeps %USERPROFILE% and
// the like working; a REG_SZ Path stays REG_SZ, so nothing in it that looks
// like a variable starts to expand.
const
  EnvironmentKey = 'Environment';

// The user Path's type, as reg.exe lists it: 1 for a plain REG_SZ, 2 for
// REG_EXPAND_SZ or no Path yet (Windows makes a new one expandable), and 0
// when the type can't be read, as when policy blocks reg.exe. Inno's own
// calls read both types alike and don't say which.
function UserPathType(): Integer;
var
  Output: TExecOutput;
  Code, I: Integer;
begin
  if not RegValueExists(HKCU, EnvironmentKey, 'Path') then
  begin
    Result := 2;
    exit;
  end;
  Result := 0;
  if ExecAndCaptureOutput(ExpandConstant('{sys}\reg.exe'), 'query "HKCU\Environment" /v Path',
    '', SW_HIDE, ewWaitUntilTerminated, Code, Output) and (Code = 0) then
    for I := 0 to GetArrayLength(Output.StdOut) - 1 do
      if Pos(' REG_EXPAND_SZ ', Output.StdOut[I]) > 0 then
        Result := 2
      else if Pos(' REG_SZ ', Output.StdOut[I]) > 0 then
        Result := 1;
end;

// Writes the user Path with the type it has. A Path whose type can't be read
// is left as it is rather than risk changing its type; the flumen command
// then isn't on PATH, and Connect writes its full path instead.
function WriteUserPath(Paths: String): Boolean;
begin
  case UserPathType() of
    1: Result := RegWriteStringValue(HKCU, EnvironmentKey, 'Path', Paths);
    2: Result := RegWriteExpandStringValue(HKCU, EnvironmentKey, 'Path', Paths);
  else
    begin
      Log('The user Path''s type could not be read, so it was left as it was.');
      Result := False;
    end;
  end;
end;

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
  else if not WriteUserPath(Kept) then
    Log('Could not remove ' + Dir + ' from the user PATH');
end;

// The folder of the install of this AppId, or '' when there is none.
function EarlierInstallDir(): String;
var
  Key: String;
begin
  Key := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\' + ExpandConstant('{#AppId}') + '_is1';
  if not RegQueryStringValue(HKA, Key, 'InstallLocation', Result) then
    Result := '';
  Result := RemoveBackslashUnlessRoot(Trim(Result));
end;

// Where setup offers to install, and where a silent one does: the folder Flumen
// is already in, or Programs\Flumen on a first install and in place of a Focus,
// whose folder has no flumen.exe.
function DefaultDir(Param: String): String;
begin
  Result := EarlierInstallDir();
  if (Result = '') or not FileExists(AddBackslash(Result) + 'flumen.exe') then
    Result := ExpandConstant('{autopf}\{#AppName}');
end;

// The install of this AppId that setup found in another folder than {app}: an
// installed Focus, before the rename, or a Flumen the user now puts in another
// folder. Its uninstaller removes its files, its
// shortcuts, its Open with entries and its PATH entry; no Focus uninstaller ever
// named the data folder, so the notes stay.
function EarlierInstallElsewhere(var Dir, Uninstaller: String): Boolean;
var
  Key: String;
begin
  Result := False;
  Dir := EarlierInstallDir();
  if Dir = '' then
    Exit;
  Key := 'Software\Microsoft\Windows\CurrentVersion\Uninstall\' + ExpandConstant('{#AppId}') + '_is1';
  if CompareText(Dir, RemoveBackslashUnlessRoot(ExpandConstant('{app}'))) = 0 then
    Exit;
  if not RegQueryStringValue(HKA, Key, 'UninstallString', Uninstaller) or (Trim(Uninstaller) = '') then
    Uninstaller := AddBackslash(Dir) + 'unins000.exe';
  Uninstaller := RemoveQuotes(Trim(Uninstaller));
  Result := True;
end;

// Before any file is copied, and before setup looks for programs to close: waits
// for a program it can't close to let go of Flumen's file. Then, for an install in
// another folder, closes its running app, runs its uninstaller silently and waits
// for it to finish. Its first process hands the work to a copy of itself in a
// temporary folder, which deletes the uninstaller's own file last, so setup waits
// for that file to go.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Dir, Uninstaller: String;
  Code, Waited: Integer;
begin
  Result := '';
  WaitWhileHeld(ExpandConstant('{app}'));
  if not EarlierInstallElsewhere(Dir, Uninstaller) then
    Exit;
  Log('Removing the earlier install in ' + Dir);
  if not CloseIn(Dir) then
  begin
    Result := 'The earlier version in ' + Dir + ' is still running. Quit it from its tray icon, then run setup again.';
    Exit;
  end;
  if FileExists(Uninstaller) then
  begin
    if not Exec(Uninstaller, '/VERYSILENT /SUPPRESSMSGBOXES /NORESTART', '', SW_HIDE, ewWaitUntilTerminated, Code) then
      Log(Format('The earlier uninstaller did not start: %s', [SysErrorMessage(Code)]));
    Waited := 0;
    while FileExists(Uninstaller) and (Waited < 60000) do
    begin
      Sleep(250);
      Waited := Waited + 250;
    end;
    if FileExists(Uninstaller) then
    begin
      Result := 'Setup could not remove the earlier version in ' + Dir + '. Uninstall it in Settings > Apps, then run setup again.';
      Exit;
    end;
  end;
  // In case the earlier uninstaller left its bin folder on the PATH.
  RemoveFromUserPath(AddBackslash(Dir) + 'bin');
  RemoveDir(Dir);
end;

// After the "remove Flumen?" prompt, so answering No leaves Flumen running.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usAppMutexCheck) and not CloseIn(ExpandConstant('{app}')) then
  begin
    SuppressibleMsgBox('{#AppName} is still running. Quit it from its tray icon, then uninstall again.',
      mbError, MB_OK, IDOK);
    Abort;
  end;
  if CurUninstallStep = usUninstall then
    RemoveFromUserPath(CommandDir());
end;
