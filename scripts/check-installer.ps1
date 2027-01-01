# Proves the setup exe from installer\flumen.iss. First the update a person
# makes: the setup of an earlier release, built from that release's own script,
# installs a Flumen into a folder of the person's choosing, which runs hidden
# with a note in its data. This setup, run over it with no folder named, must
# quit it, replace it in that folder without a reboot, keep the note, the
# folder, the PATH and the Open with entries, and leave one entry in
# Settings > Apps and one shortcut. Then, once that one is uninstalled, a
# silent per-user install into an empty folder, with pdfium.dll and its notices
# beside the exe and Flumen in Explorer's Open with list for .pdf (never the
# default), a launch of the installed exe on empty data that opens on Home
# and hides to the tray with its icon off, then the same setup
# again over that running Flumen, which must quit it and replace the exe
# without a reboot. Then a silent uninstall while a Flumen runs hidden the same
# way. The uninstall must quit it, remove the files, the Start menu shortcut,
# and the Settings > Apps entry, and keep the data.
#
# During the update and the last uninstall another program has Flumen's exe open
# for some seconds, one that setup can't close, as a service of Windows that
# inspects a new exe does. Both must wait for it.
#
# The earlier setup holds this build's exes, with a few bytes added that tell
# them apart. To update from a real build of an earlier release, pass the
# folder of a checkout of it, built in release with its bins, as -OldSource.
#
# The setup is built with an app id and name of this run's own, so the
# check never touches a real install's shortcut or uninstall entry, and two
# checkouts can run it at once.
param(
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-installer'),
    # The release whose setup is updated from.
    [string]$OldTag = 'flumen-v1.0.3',
    [string]$OldSource
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
$utf8 = [Text.UTF8Encoding]::new($false)

$script:failures = 0
$script:passes = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}

function Get-ImportedDlls([string]$path) {
    $b = [IO.File]::ReadAllBytes($path)
    $pe = [BitConverter]::ToInt32($b, 0x3C)
    if ([BitConverter]::ToUInt32($b, $pe) -ne 0x4550) { throw "$path is not a PE file" }
    $opt = $pe + 24
    if ([BitConverter]::ToUInt16($b, $opt) -ne 0x20B) { throw "$path is not a 64-bit PE file" }
    $sectionCount = [BitConverter]::ToUInt16($b, $pe + 6)
    $sections = $opt + [BitConverter]::ToUInt16($b, $pe + 20)
    $toOffset = {
        param($rva)
        for ($i = 0; $i -lt $sectionCount; $i++) {
            $s = $sections + 40 * $i
            $va = [BitConverter]::ToUInt32($b, $s + 12)
            if ($rva -ge $va -and $rva -lt $va + [BitConverter]::ToUInt32($b, $s + 8)) { return $rva - $va + [BitConverter]::ToUInt32($b, $s + 20) }
        }
        throw "RVA $rva is in no section of $path"
    }
    for ($d = & $toOffset ([BitConverter]::ToUInt32($b, $opt + 120)); ($nameRva = [BitConverter]::ToUInt32($b, $d + 12)) -ne 0; $d += 20) {
        $n = & $toOffset $nameRva
        [Text.Encoding]::ASCII.GetString($b, $n, [Array]::IndexOf($b, [byte]0, $n) - $n)
    }
}

$id = "FlumenInstallerCheck$PID"
$name = "Flumen installer check $PID"
$progId = "FlumenInstallerCheck$PID.PDF"
$fileProgId = "FlumenInstallerCheck$PID.File"
# The key uninstall removes for the click on a notification, which only an
# installed Flumen before Windows 11 has.
$toastClass = "FlumenInstallerCheck$PID"
# What the setup takes out of an install from before Flumen had its name. This
# run's own, so a real one is never touched.
$legacyDefines = "LegacyPdfProgId=FlumenInstallerCheck$PID.LegacyPDF", "LegacyFileProgId=FlumenInstallerCheck$PID.LegacyFile"
$openWith = 'HKCU:\Software\Classes\.pdf\OpenWithProgids'
$progKey = "HKCU:\Software\Classes\$progId"
$pdfDefault = (Get-ItemProperty 'HKCU:\Software\Classes\.pdf' -ErrorAction SilentlyContinue).'(default)'
$hadOpenWith = Test-Path $openWith
$version = (Select-String -Path 'crates\flumen\Cargo.toml' -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
$uninstallKeys = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall'
$entryKey = Join-Path $uninstallKeys "${id}_is1"
$programs = [Environment]::GetFolderPath('Programs')
$desktop = [Environment]::GetFolderPath('DesktopDirectory')
$shortcut = Join-Path $programs "$name.lnk"
$app = Join-Path $Data 'app'
# Where the setup goes when nothing names a folder and none is installed.
$defaultApp = Join-Path $env:LOCALAPPDATA "Programs\$name"
$dataDir = Join-Path $Data 'data'
$oldDataDir = Join-Path $Data 'old-data'

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dataDir, $oldDataDir | Out-Null

if (-not $OldSource) {
    git rev-parse -q --verify "refs/tags/$OldTag" | Out-Null
    if ($LASTEXITCODE -ne 0) { throw "this clone has no tag $OldTag, whose setup is updated from. Fetch the tags with: git fetch --tags" }
}

$setup = & "$PSScriptRoot\build-installer.ps1" -OutDir (Join-Path $Data 'out') -Define "AppId=$id", "AppName=$name", "PdfProgId=$progId", "FileProgId=$fileProgId", "ToastClass=$toastClass", $legacyDefines[0], $legacyDefines[1] | Select-Object -Last 1
"setup $setup $('{0:N1}' -f ((Get-Item $setup).Length / 1MB)) MB"

# The earlier release's setup, from its own script.
function Find-Iscc {
    $onPath = Get-Command iscc -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }
    foreach ($key in 'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1',
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Inno Setup 6_is1') {
        $dir = (Get-ItemProperty $key -ErrorAction SilentlyContinue).InstallLocation
        if ($dir -and (Test-Path (Join-Path $dir 'ISCC.exe'))) { return Join-Path $dir 'ISCC.exe' }
    }
    throw 'Inno Setup is missing'
}
if ($OldSource) {
    $oldRoot = (Resolve-Path $OldSource).Path
} else {
    $oldRoot = Join-Path $Data 'old-src'
    New-Item -ItemType Directory -Force "$oldRoot\target\release", "$oldRoot\target\pdfium\bin" | Out-Null
    git archive --format=zip -o "$Data\old-src.zip" $OldTag installer LICENSE-BINARY.txt crates/flumen/assets/flumen.ico crates/flumen/skill/LICENSE crates/flumen/Cargo.toml
    if ($LASTEXITCODE -ne 0) { throw "no installer files in $OldTag" }
    Expand-Archive "$Data\old-src.zip" $oldRoot -Force
    foreach ($exeName in 'flumen.exe', 'flumen-cli.exe') {
        [IO.File]::WriteAllBytes("$oldRoot\target\release\$exeName", [IO.File]::ReadAllBytes("$PWD\target\release\$exeName") + [Text.Encoding]::ASCII.GetBytes('earlier release'))
    }
    Copy-Item 'target\pdfium\bin\pdfium.dll' "$oldRoot\target\pdfium\bin"
    Copy-Item 'target\THIRD-PARTY-NOTICES.html' "$oldRoot\target"
}
$oldVersion = (Select-String -Path "$oldRoot\crates\flumen\Cargo.toml" -Pattern '^version = "([^"]+)"' | Select-Object -First 1).Matches[0].Groups[1].Value
& (Find-Iscc) /Q "/DAppVersion=$oldVersion" "/DAppId=$id" "/DAppName=$name" "/DPdfProgId=$progId" "/DFileProgId=$fileProgId" "/D$($legacyDefines[0])" "/D$($legacyDefines[1])" "/O$Data\old-out" "$oldRoot\installer\flumen.iss"
if ($LASTEXITCODE -ne 0) { throw "iscc failed on the setup of $oldVersion with exit code $LASTEXITCODE" }
$oldSetup = Join-Path $Data "old-out\Flumen-$oldVersion-setup.exe"
"earlier setup $oldSetup$(if ($OldSource) { " from $OldSource" } else { " from $OldTag" })"

function Get-Entries {
    @(Get-ChildItem $programs, $desktop -Name) + @(Get-ChildItem $uninstallKeys -Name)
}

$exe = "$app\flumen.exe"
$replay = Join-Path $Data 'hide.json'
$homeDir = Join-Path $Data 'home'
New-Item -ItemType Directory -Force "$homeDir\Roaming", "$homeDir\Local" | Out-Null

# The icon setting persists in the data folder, so only the first launch toggles it off.
# Text goes into a new scratch note, as an earlier release's own first launch
# would open too.
function Start-HiddenFlumen([bool]$turnIconOff, [string]$On = $dataDir, [string]$Text) {
    $steps = @(
        @{ at = 0; wait = 'rail' }
        if ($Text) { @{ at = 20; key = 'ctrl-n' }; @{ at = 30; wait = 'note-name' }; @{ at = 50; text = $Text } }
        if ($turnIconOff) { @{ at = 100; os = 'tray-menu'; item = 'toggle' } }
        @{ at = 110; gone = 'icon' }
        @{ at = 200; close = 'main' }
        @{ at = 210; gone = 'main' }
    )
    [IO.File]::WriteAllText($replay, (ConvertTo-Json -InputObject $steps -Compress), $utf8)
    $psi = [Diagnostics.ProcessStartInfo]::new($exe)
    # What the app keeps outside its data folder goes to a folder of the check's.
    $psi.Environment['USERPROFILE'] = $psi.Environment['HOME'] = $homeDir
    $psi.Environment['APPDATA'] = "$homeDir\Roaming"
    $psi.Environment['LOCALAPPDATA'] = "$homeDir\Local"
    foreach ($a in @('--data-dir', $On, '--no-activate', '--replay', $replay, '--report-focus')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.StandardOutputEncoding = $utf8
    $psi.UseShellExecute = $false
    $run = [pscustomobject]@{ Process = [Diagnostics.Process]::Start($psi); Lines = [Collections.Generic.List[string]]::new() }
    $stderr = $run.Process.StandardError.ReadToEndAsync()
    while ($true) {
        $read = $run.Process.StandardOutput.ReadLineAsync()
        if (-not $read.Wait(60000) -or $null -eq $read.Result) { throw "the replay stopped before the window hid: $($stderr.Result)" }
        $run.Lines.Add($read.Result)
        if ($read.Result -match "^replay step=$($steps.Count - 1) ") { break }
    }
    Start-Sleep -Milliseconds 300
    $run
}

# Holds the exe open for $seconds in a program that gives nobody the right to end
# it. Restart Manager says of it what it says of a service of Windows: permission
# denied. Returns once the file is held.
function Start-Holder([int]$seconds) {
    $code = @'
$d = [IntPtr]::Zero
$rights = Add-Type -PassThru -Name Rights -Namespace Check -MemberDefinition @"
[DllImport("advapi32.dll", SetLastError = true, CharSet = CharSet.Unicode)] public static extern bool ConvertStringSecurityDescriptorToSecurityDescriptor(string text, uint revision, out IntPtr descriptor, IntPtr size);
[DllImport("advapi32.dll", SetLastError = true)] public static extern bool SetKernelObjectSecurity(IntPtr handle, uint part, IntPtr descriptor);
[DllImport("kernel32.dll")] public static extern IntPtr GetCurrentProcess();
"@
# Everyone may ask what it is and wait for it, and nothing else.
if (-not $rights::ConvertStringSecurityDescriptorToSecurityDescriptor('D:P(A;;0x101000;;;WD)', 1, [ref]$d, [IntPtr]::Zero)) { throw 'no descriptor' }
if (-not $rights::SetKernelObjectSecurity($rights::GetCurrentProcess(), 4, $d)) { throw 'rights not set' }
$file = [IO.File]::Open($env:FLUMEN_CHECK_HOLD, 'Open', 'Read', 'Read')
'held'
Start-Sleep ([int]$env:FLUMEN_CHECK_HOLD_FOR)
$file.Dispose()
'@
    $psi = [Diagnostics.ProcessStartInfo]::new((Get-Process -Id $PID).Path)
    foreach ($a in '-NoProfile', '-NonInteractive', '-Command', $code) { $psi.ArgumentList.Add($a) }
    $psi.Environment['FLUMEN_CHECK_HOLD'] = $exe
    $psi.Environment['FLUMEN_CHECK_HOLD_FOR'] = "$seconds"
    $psi.RedirectStandardOutput = $true
    $psi.UseShellExecute = $false
    $psi.CreateNoWindow = $true
    $holder = [Diagnostics.Process]::Start($psi)
    if ($holder.StandardOutput.ReadLine() -ne 'held') { throw "nothing holds $exe" }
}
function Check-Waited([string]$log, [string]$by) {
    $line = Select-String -Path "$Data\$log" -Pattern 'Waited (\d+) ms for the file' | Select-Object -First 1
    $waited = if ($line) { [int]$line.Matches[0].Groups[1].Value } else { 0 }
    Check ($waited -ge 1000) "$by waited for the program it can't close to let go of the exe ($waited ms)"
}

function Assert-Quit($run, [string]$by) {
    $p = $run.Process
    $quit = $p.WaitForExit(10000)
    if (-not $quit) { Stop-Process -Id $p.Id -Force }
    $p.WaitForExit()
    Check ($quit -and $p.ExitCode -eq 0) "$by quit the running Flumen with exit code 0 ($(if ($quit) { $p.ExitCode } else { 'still running' }))"
    foreach ($line in $p.StandardOutput.ReadToEnd() -split "`r?`n") { if ($line) { $run.Lines.Add($line) } }
    Check (@($run.Lines | Where-Object { $_ -like 'clock-offset=*' }).Count -eq 1) "Flumen ran its quit hook when $by closed it, so the writer flushed before it exited"
}

# What an install by this setup must hold, however it got there.
function Check-Install([string]$by) {
    $files = @(Get-ChildItem $app -Name -ErrorAction SilentlyContinue | Sort-Object)
    Check (($files -join ',') -eq 'bin,flumen.exe,LICENSE.txt,notices,pdfium.dll,unins000.dat,unins000.exe') "${by}: the install folder holds the exe, the command's folder, the licence, PDFium, the notices, and the uninstaller ($($files -join ','))"
    Check ((Get-FileHash "$app\LICENSE.txt").Hash -eq (Get-FileHash 'LICENSE-BINARY.txt').Hash) "${by}: the installed LICENSE.txt is LICENSE-BINARY.txt"
    Check ((Test-Path "$app\notices\THIRD-PARTY-NOTICES.html") -and (Test-Path "$app\notices\skill-templates-MIT.txt") -and (Test-Path "$app\notices\phosphor.txt")) "${by}: the Rust libraries' notices, the skill templates' licence and Phosphor's notice are installed"
    Check ((@(Get-ChildItem "$app\bin" -Name) -join ',') -eq 'flumen.exe') "${by}: bin holds only the flumen command"
    Check ((Get-FileHash "$app\pdfium.dll").Hash -eq (Get-FileHash 'target\pdfium\bin\pdfium.dll').Hash) "${by}: the installed pdfium.dll is the pinned one"
    Check (Test-Path "$app\notices\pdfium\pdfium.txt") "${by}: PDFium's licence notice is installed"
    $listed = (Test-Path $openWith) -and ((Get-Item $openWith).GetValueNames() -contains $progId)
    Check $listed "${by}: Flumen is in the Open with list for .pdf ($progId)"
    $command = (Get-ItemProperty "$progKey\shell\open\command" -ErrorAction SilentlyContinue).'(default)'
    Check ($command -eq "`"$app\flumen.exe`" `"%1`"") "${by}: Open with runs the installed exe on the file ($command)"
    $nowDefault = (Get-ItemProperty 'HKCU:\Software\Classes\.pdf' -ErrorAction SilentlyContinue).'(default)'
    Check ($nowDefault -eq $pdfDefault) "${by}: Flumen is not made the default PDF app ($nowDefault)"
    $added = @(Get-Entries | Where-Object { $_ -notin $before })
    Check (($added -join ',') -eq "$name.lnk,${id}_is1") "${by}: the setup adds only a Start menu shortcut and an uninstall entry, no desktop shortcut ($($added -join ','))"
    $target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
    Check ($target -eq $exe) "${by}: the shortcut opens the installed exe ($target)"
    $entry = Get-ItemProperty $entryKey -ErrorAction SilentlyContinue
    Check ($entry -and $entry.DisplayName -eq "$name version $version" -and $entry.DisplayVersion -eq $version -and $entry.InstallLocation -eq "$app\" -and $entry.UninstallString -eq "`"$app\unins000.exe`"") "${by}: the uninstall entry names the app, the version from Cargo.toml, and the folder ($($entry.DisplayName); $($entry.DisplayVersion); $($entry.InstallLocation))"
    Check ($entry -and $entry.Publisher -eq 'Tikkaaa3' -and $entry.URLInfoAbout -eq 'https://flumennote.app') "${by}: Settings > Apps shows the publisher and the website ($($entry.Publisher); $($entry.URLInfoAbout))"
    $crt = @(Get-ImportedDlls $exe | Where-Object { $_ -match '^(vcruntime|msvcp)' })
    Check ($crt.Count -eq 0) "${by}: the installed exe imports no VC++ redistributable DLL, which a clean PC lacks ($($crt -join ','))"
}

function Install-Silently([string]$with, [string]$log, [string]$into) {
    $list = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/CURRENTUSER', '/NORESTART', "/LOG=`"$Data\$log`"")
    if ($into) { $list += "/DIR=`"$into`"" }
    (Start-Process $with -Wait -PassThru -ArgumentList $list).ExitCode
}
function Check-NoReboot([string]$log) {
    $pending = @((Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager' -ErrorAction SilentlyContinue).PendingFileRenameOperations | Where-Object { $_ -and $_.Contains($app) })
    Check ((Select-String -Path "$Data\$log" -SimpleMatch 'Need to restart Windows? No' -Quiet) -and $pending.Count -eq 0) "setup queued no replace for the next reboot ($($pending -join ','))"
}

$before = Get-Entries
# Setup never adds the command's folder to PATH (the app does, on Connect), so
# the real user PATH never holds the test's folder; the checks below prove it
# stays as it was.
function Get-UserPath { (Get-Item 'HKCU:\Environment').GetValue('Path', $null, 'DoNotExpandEnvironmentNames') }
$pathBefore = Get-UserPath
$running = $null
try {
    # The update from an earlier release, into a folder other than the usual one.
    $code = Install-Silently $oldSetup 'old-install.log' $app
    $entry = Get-ItemProperty $entryKey -ErrorAction SilentlyContinue
    Check ($code -eq 0 -and (Test-Path $exe) -and (Test-Path "$app\bin\flumen.exe") -and (Test-Path $shortcut) -and $entry.DisplayVersion -eq $oldVersion) "the setup of $oldVersion installs it ($code; $($entry.DisplayVersion))"
    $oldHash = (Get-FileHash $exe).Hash
    $kept = 'Kept through the update'
    $running = Start-HiddenFlumen $true $oldDataDir $kept
    Check (-not $running.Process.HasExited) "the installed $oldVersion runs hidden to the tray"
    Start-Holder 10
    $code = Install-Silently $setup 'update.log'
    Check ($code -eq 0) "setup over the running $oldVersion exits 0 ($code)"
    Check-Waited 'update.log' 'the update'
    Assert-Quit $running 'the update'
    $running = $null
    Check ((Test-Path $exe) -and -not (Test-Path $defaultApp)) "the update stays in the folder the person chose ($((Get-ItemProperty $entryKey -ErrorAction SilentlyContinue).InstallLocation))"
    Check (-not (Select-String -Path "$Data\update.log" -SimpleMatch 'Removing the earlier install' -Quiet)) 'the update uninstalls nothing, so what the app added for the person, such as its folder on PATH, stays'
    Check-NoReboot 'update.log'
    $now = if (Test-Path $exe) { (Get-FileHash $exe).Hash }
    Check ($now -ne $oldHash -and $now -eq (Get-FileHash 'target\release\flumen.exe').Hash) 'the update replaced the exe with the built one'
    Check-Install 'the update'
    Check ((Get-UserPath) -eq $pathBefore) 'the update leaves the user PATH as it was'
    $running = Start-HiddenFlumen $false $oldDataDir
    Check (-not $running.Process.HasExited) 'the updated Flumen opens the data the earlier one left, its icon still off'
    $p = Start-Process "$app\unins000.exe" -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$Data\update-uninstall.log`""
    Assert-Quit $running 'the uninstall after the update'
    $running = $null
    $deadline = [DateTime]::Now.AddSeconds(15)
    while ((Test-Path $app) -and [DateTime]::Now -lt $deadline) { Start-Sleep -Milliseconds 200 }
    $left = @(Get-Entries | Where-Object { $_ -notin $before })
    Check ($p.ExitCode -eq 0 -and -not (Test-Path $app) -and $left.Count -eq 0) "uninstalling after the update leaves nothing of either version ($($left -join ','))"
    $dump = @(& 'target\release\examples\dump.exe' $oldDataDir 2>$null)
    Check (@($dump | Where-Object { $_ -ceq "p [] `"$kept`"" }).Count -eq 1) 'the note is in the data after the update and the uninstall'

    # A clean install.
    $code = Install-Silently $setup 'install.log' $app
    Check ($code -eq 0) "a clean install exits 0 ($code)"
    Check-Install 'a clean install'
    Check ((Get-UserPath) -eq $pathBefore) 'setup leaves the user PATH as it was'

    $stale = [DateTime]::new(2000, 1, 1)
    (Get-Item $exe).LastWriteTime = $stale
    $running = Start-HiddenFlumen $true
    Check (-not $running.Process.HasExited) "the installed Flumen runs hidden to the tray with its icon off"

    $code = Install-Silently $setup 'upgrade.log' $app
    Check ($code -eq 0) "setup over the running Flumen exits 0 ($code)"
    Assert-Quit $running 'setup'
    $homeLine = @($running.Lines | Where-Object { $_ -like 'tabs snapshot=*' })[0]
    Check ($homeLine -match '^tabs snapshot=\d+ view=home tabs=\[\] ') "the installed exe opened on Home with no tabs ($homeLine)"
    Check-NoReboot 'upgrade.log'
    $written = (Get-Item $exe).LastWriteTime
    Check ($written -ne $stale -and (Get-FileHash $exe).Hash -eq (Get-FileHash 'target\release\flumen.exe').Hash) "setup replaced the installed exe with the built one (written $written)"

    $running = Start-HiddenFlumen $false
    Check (-not $running.Process.HasExited) "the upgraded Flumen runs hidden to the tray with its icon off"
    Start-Holder 5
    $p = Start-Process "$app\unins000.exe" -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$Data\uninstall.log`""
    Check ($p.ExitCode -eq 0) "uninstall exits 0 ($($p.ExitCode))"
    Check-Waited 'uninstall.log' 'the uninstall'
    Assert-Quit $running 'uninstall'
    $rmFailures = @(Select-String -Path "$Data\uninstall.log" -SimpleMatch 'Restart Manager failed' | ForEach-Object { $_.Line.Trim() })
    Check ($rmFailures.Count -eq 0) "the uninstall logged no Restart Manager failure ($($rmFailures -join '; '))"

    $deadline = [DateTime]::Now.AddSeconds(15)
    while ((Test-Path $app) -and [DateTime]::Now -lt $deadline) { Start-Sleep -Milliseconds 200 }
    Check (-not (Test-Path $app)) 'the install folder is gone'
    Check (-not (Test-Path $shortcut)) 'the Start menu shortcut is gone'
    Check (-not (Test-Path $entryKey)) 'the uninstall entry is gone'
    $left = @(Get-Entries | Where-Object { $_ -notin $before })
    Check ($left.Count -eq 0) "the uninstall leaves nothing in the Start menu, on the desktop, or among uninstall entries ($($left -join ','))"
    Check (Test-Path (Join-Path $dataDir 'flumen.db')) 'the data folder is kept'
    Check ((Get-UserPath) -eq $pathBefore) 'the reinstall and the uninstall leave the user PATH as it was'
    $stillListed = (Test-Path $openWith) -and ((Get-Item $openWith).GetValueNames() -contains $progId)
    Check (-not $stillListed -and -not (Test-Path $progKey)) 'the uninstall takes Flumen out of the Open with list and removes its ProgID'
    Check ((Test-Path $openWith) -eq $hadOpenWith) "the uninstall leaves the .pdf Open with key as it found it (there before: $hadOpenWith)"
} finally {
    if ($running -and -not $running.Process.HasExited) { Stop-Process -Id $running.Process.Id -Force }
    Remove-Item -Force $shortcut -ErrorAction SilentlyContinue
    Remove-Item -Force (Join-Path $desktop "$name.lnk") -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $entryKey -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $progKey -ErrorAction SilentlyContinue
    if (Test-Path $openWith) { Remove-ItemProperty -Path $openWith -Name $progId -ErrorAction SilentlyContinue }
    # What an update that went to the usual folder could leave.
    foreach ($dir in $app, $defaultApp) {
        if (Test-Path "$dir\unins000.exe") { Start-Process "$dir\unins000.exe" -Wait -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -ErrorAction SilentlyContinue }
    }
    Remove-Item -Recurse -Force "HKCU:\Software\Classes\$fileProgId" -ErrorAction SilentlyContinue
    foreach ($ext in '.md', '.markdown', '.txt', '.png', '.jpg', '.jpeg', '.gif', '.webp', '.bmp') {
        $key = "HKCU:\Software\Classes\$ext\OpenWithProgids"
        if (Test-Path $key) {
            Remove-ItemProperty -Path $key -Name $fileProgId -ErrorAction SilentlyContinue
        }
    }
}

if ($script:failures) {
    "check-installer: $script:failures failed, $script:passes passed. Logs in $Data"
    exit 1
}
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-installer: all $script:passes passed"
