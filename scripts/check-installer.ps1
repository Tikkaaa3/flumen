# Proves the setup exe from installer\flumen.iss. First the upgrade from Focus:
# the setup Focus shipped before the rename, built from that commit's script,
# installs a Focus whose app runs hidden, and Flumen's setup, into another
# folder, must quit it, uninstall it, and leave one app, no Focus shortcut or
# Open with entry, and the data as it was. Then a silent per-user install
# into a temp folder, with pdfium.dll and its notices beside the exe and
# Flumen in Explorer's Open with list for .pdf (never the default), a launch of the installed exe on empty data that
# opens on a new scratch note and hides to the tray with its icon off, then the same
# setup again over that running Flumen, which must quit it and replace the
# exe without a reboot. Then a silent uninstall while a Flumen runs hidden
# the same way. The uninstall must quit it, remove the files, the Start
# menu shortcut, and the Settings > Apps entry, and keep the data.
#
# The setup is built with an app id and name of this run's own, so the
# check never touches a real install's shortcut or uninstall entry, and two
# checkouts can run it at once.
param(
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) 'flumen-check-installer')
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
# The Focus this run installs first, under the same app id, and its ProgIDs.
$legacyName = "Focus installer check $PID"
$legacyProgId = "FlumenInstallerCheck$PID.LegacyPDF"
$legacyFileProgId = "FlumenInstallerCheck$PID.LegacyFile"
$legacyKey = "HKCU:\Software\Classes\$legacyProgId"
$legacyShortcut = Join-Path ([Environment]::GetFolderPath('Programs')) "$legacyName.lnk"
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
$legacyApp = Join-Path $Data 'focus-app'
$dataDir = Join-Path $Data 'data'

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force $dataDir | Out-Null

$setup = & "$PSScriptRoot\build-installer.ps1" -OutDir (Join-Path $Data 'out') -Define "AppId=$id", "AppName=$name", "PdfProgId=$progId", "FileProgId=FlumenInstallerCheck$PID.File", "LegacyPdfProgId=$legacyProgId", "LegacyFileProgId=$legacyFileProgId" | Select-Object -Last 1
"setup $setup $('{0:N1}' -f ((Get-Item $setup).Length / 1MB)) MB"

# The setup Focus shipped: installer\focus.iss as it was before the rename, built
# in a folder of its own from this build's exes under Focus's file names.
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
$legacyRoot = Join-Path $Data 'legacy-src'
foreach ($dir in 'installer\notices', 'target\release', 'target\pdfium\bin', 'crates\focus\assets') {
    New-Item -ItemType Directory -Force (Join-Path $legacyRoot $dir) | Out-Null
}
$legacyIss = Join-Path $legacyRoot 'installer\focus.iss'
[IO.File]::WriteAllText($legacyIss, ((& git show '6d583473:installer/focus.iss') -join "`r`n"), $utf8)
if ($LASTEXITCODE -ne 0) { throw 'git show of the Focus installer failed' }
Copy-Item 'target\release\flumen.exe' (Join-Path $legacyRoot 'target\release\focus.exe')
Copy-Item 'target\release\flumen-cli.exe' (Join-Path $legacyRoot 'target\release\focus-cli.exe')
Copy-Item 'target\pdfium\bin\pdfium.dll' (Join-Path $legacyRoot 'target\pdfium\bin')
Copy-Item -Recurse 'installer\notices\*' (Join-Path $legacyRoot 'installer\notices')
Copy-Item 'crates\flumen\assets\flumen.ico' (Join-Path $legacyRoot 'crates\focus\assets\focus.ico')
& (Find-Iscc) /Q '/DAppVersion=1.0.0' "/DAppId=$id" "/DAppName=$legacyName" "/DPdfProgId=$legacyProgId" "/DFileProgId=$legacyFileProgId" "/O$Data\legacy-out" $legacyIss
if ($LASTEXITCODE -ne 0) { throw "iscc failed on the Focus installer with exit code $LASTEXITCODE" }
$legacySetup = Join-Path $Data 'legacy-out\Focus-1.0.0-setup.exe'

function Get-Entries {
    @(Get-ChildItem $programs, $desktop -Name) + @(Get-ChildItem $uninstallKeys -Name)
}

$exe = "$app\flumen.exe"
$replay = Join-Path $Data 'hide.json'

# The icon setting persists in the data folder, so only the first launch toggles it off.
function Start-HiddenFlumen([bool]$turnIconOff, [string]$Exe = $exe) {
    $steps = @(
        @{ at = 0; wait = 'note-name' }
        if ($turnIconOff) { @{ at = 100; os = 'tray-menu'; item = 'toggle' } }
        @{ at = 110; gone = 'icon' }
        @{ at = 200; close = 'main' }
        @{ at = 210; gone = 'main' }
    )
    [IO.File]::WriteAllText($replay, (ConvertTo-Json -InputObject $steps -Compress), $utf8)
    $psi = [Diagnostics.ProcessStartInfo]::new($Exe)
    foreach ($a in @('--data-dir', $dataDir, '--no-activate', '--replay', $replay, '--report-focus')) { $psi.ArgumentList.Add($a) }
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

function Assert-Quit($run, [string]$by) {
    $p = $run.Process
    $quit = $p.WaitForExit(10000)
    if (-not $quit) { Stop-Process -Id $p.Id -Force }
    $p.WaitForExit()
    Check ($quit -and $p.ExitCode -eq 0) "$by quit the running Flumen with exit code 0 ($(if ($quit) { $p.ExitCode } else { 'still running' }))"
    foreach ($line in $p.StandardOutput.ReadToEnd() -split "`r?`n") { if ($line) { $run.Lines.Add($line) } }
    Check (@($run.Lines | Where-Object { $_ -like 'clock-offset=*' }).Count -eq 1) "Flumen ran its quit hook when $by closed it, so the writer flushed before it exited"
}

$before = Get-Entries
# Setup never adds the command's folder to PATH (the app does, on Connect), and
# the old Focus setup's task is left out, so the real user PATH never holds the
# test's folder; the checks below prove it stays as it was.
function Get-UserPath { (Get-Item 'HKCU:\Environment').GetValue('Path', $null, 'DoNotExpandEnvironmentNames') }
$pathBefore = Get-UserPath
$running = $null
try {
    # The upgrade from Focus: Focus installed, its app running hidden on the data.
    $p = Start-Process $legacySetup -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/CURRENTUSER', '/NORESTART', '/MERGETASKS="!addtopath"', "/DIR=`"$legacyApp`"", "/LOG=`"$Data\legacy-install.log`""
    Check ($p.ExitCode -eq 0 -and (Test-Path "$legacyApp\focus.exe") -and (Test-Path "$legacyApp\bin\focus.exe") -and (Test-Path $legacyShortcut) -and (Test-Path $legacyKey)) "Focus's own setup installs Focus, its shortcut, and its Open with entry ($($p.ExitCode))"
    $running = Start-HiddenFlumen $true "$legacyApp\focus.exe"
    Check (-not $running.Process.HasExited) 'the installed Focus runs hidden to the tray'
    $p = Start-Process $setup -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/CURRENTUSER', '/NORESTART', "/DIR=`"$app`"", "/LOG=`"$Data\install.log`""
    Check ($p.ExitCode -eq 0) "setup over the running Focus exits 0 ($($p.ExitCode))"
    Assert-Quit $running 'the upgrade from Focus'
    $running = $null
    Check (-not (Test-Path $legacyApp)) "the upgrade removes Focus's folder"
    Check (-not (Test-Path $legacyShortcut)) "the upgrade removes Focus's Start menu shortcut"
    $legacyListed = (Test-Path $openWith) -and ((Get-Item $openWith).GetValueNames() -contains $legacyProgId)
    Check (-not $legacyListed -and -not (Test-Path $legacyKey)) "the upgrade takes Focus out of the Open with list and removes its ProgID"
    Check ((Select-String -Path "$Data\install.log" -SimpleMatch "Removing the earlier install in $legacyApp" -Quiet)) "setup found Focus in its own folder and uninstalled it (see install.log)"
    Check (Test-Path (Join-Path $dataDir 'flumen.db')) 'the upgrade keeps the data folder'
    $files = @(Get-ChildItem $app -Name | Sort-Object)
    Check (($files -join ',') -eq 'bin,flumen.exe,LICENSE.txt,notices,pdfium.dll,unins000.dat,unins000.exe') "the install folder holds the exe, the command's folder, the licence, PDFium, the notices, and the uninstaller ($($files -join ','))"
    Check ((Get-FileHash "$app\LICENSE.txt").Hash -eq (Get-FileHash 'LICENSE-BINARY.txt').Hash) 'the installed LICENSE.txt is LICENSE-BINARY.txt'
    Check ((Test-Path "$app\notices\THIRD-PARTY-NOTICES.html") -and (Test-Path "$app\notices\skill-templates-MIT.txt") -and (Test-Path "$app\notices\phosphor.txt")) "the Rust libraries' notices, the skill templates' licence and Phosphor's notice are installed"
    Check ((@(Get-ChildItem "$app\bin" -Name) -join ',') -eq 'flumen.exe') 'bin holds only the flumen command'
    Check ((Get-UserPath) -eq $pathBefore) 'setup leaves the user PATH as it was'
    Check ((Get-FileHash "$app\pdfium.dll").Hash -eq (Get-FileHash 'target\pdfium\bin\pdfium.dll').Hash) 'the installed pdfium.dll is the pinned one'
    Check (Test-Path "$app\notices\pdfium\pdfium.txt") "PDFium's licence notice is installed"
    $listed = (Test-Path $openWith) -and ((Get-Item $openWith).GetValueNames() -contains $progId)
    Check $listed "Flumen is in the Open with list for .pdf ($progId)"
    $command = (Get-ItemProperty "$progKey\shell\open\command" -ErrorAction SilentlyContinue).'(default)'
    Check ($command -eq "`"$app\flumen.exe`" `"%1`"") "Open with runs the installed exe on the file ($command)"
    $nowDefault = (Get-ItemProperty 'HKCU:\Software\Classes\.pdf' -ErrorAction SilentlyContinue).'(default)'
    Check ($nowDefault -eq $pdfDefault) "Flumen is not made the default PDF app ($nowDefault)"
    $added = @(Get-Entries | Where-Object { $_ -notin $before })
    Check (($added -join ',') -eq "$name.lnk,${id}_is1") "the setup adds only a Start menu shortcut and an uninstall entry, no desktop shortcut ($($added -join ','))"
    $target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
    Check ($target -eq $exe) "the shortcut opens the installed exe ($target)"
    $entry = Get-ItemProperty $entryKey -ErrorAction SilentlyContinue
    Check ($entry -and $entry.DisplayName -eq "$name version $version" -and $entry.DisplayVersion -eq $version -and $entry.InstallLocation -eq "$app\" -and $entry.UninstallString -eq "`"$app\unins000.exe`"") "the uninstall entry names the app, the version from Cargo.toml, and the folder ($($entry.DisplayName); $($entry.DisplayVersion); $($entry.InstallLocation))"
    Check ($entry -and $entry.Publisher -eq 'Tikkaaa3' -and $entry.URLInfoAbout -eq 'https://flumennote.app') "Settings > Apps shows the publisher and the website ($($entry.Publisher); $($entry.URLInfoAbout))"
    $crt = @(Get-ImportedDlls $exe | Where-Object { $_ -match '^(vcruntime|msvcp)' })
    Check ($crt.Count -eq 0) "the installed exe imports no VC++ redistributable DLL, which a clean PC lacks ($($crt -join ','))"

    $stale = [DateTime]::new(2000, 1, 1)
    (Get-Item $exe).LastWriteTime = $stale
    $running = Start-HiddenFlumen $false
    Check (-not $running.Process.HasExited) "the installed Flumen runs hidden to the tray with its icon off"

    $p = Start-Process $setup -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/CURRENTUSER', '/NORESTART', "/DIR=`"$app`"", "/LOG=`"$Data\upgrade.log`""
    Check ($p.ExitCode -eq 0) "setup over the running Flumen exits 0 ($($p.ExitCode))"
    Assert-Quit $running 'setup'
    $homeLine = @($running.Lines | Where-Object { $_ -like 'space-tags snapshot=*' })[0]
    Check ($homeLine -match '^space-tags snapshot=\d+ space="Untitled" .* focus=editor ') "the installed exe opened on a new scratch note with the caret in it ($homeLine)"
    $pending = @((Get-ItemProperty 'HKLM:\SYSTEM\CurrentControlSet\Control\Session Manager' -ErrorAction SilentlyContinue).PendingFileRenameOperations | Where-Object { $_ -and $_.Contains($app) })
    Check ((Select-String -Path "$Data\upgrade.log" -SimpleMatch 'Need to restart Windows? No' -Quiet) -and $pending.Count -eq 0) "setup queued no replace for the next reboot ($($pending -join ','))"
    $written = (Get-Item $exe).LastWriteTime
    Check ($written -ne $stale -and (Get-FileHash $exe).Hash -eq (Get-FileHash 'target\release\flumen.exe').Hash) "setup replaced the installed exe with the built one (written $written)"

    $running = Start-HiddenFlumen $false
    Check (-not $running.Process.HasExited) "the upgraded Flumen runs hidden to the tray with its icon off"
    $p = Start-Process "$app\unins000.exe" -Wait -PassThru -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', "/LOG=`"$Data\uninstall.log`""
    Check ($p.ExitCode -eq 0) "uninstall exits 0 ($($p.ExitCode))"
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
    Check ((Get-UserPath) -eq $pathBefore) 'the upgrade and the uninstall leave the user PATH as it was'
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
    # What a failed upgrade from the test Focus could leave.
    if (Test-Path "$legacyApp\unins000.exe") { Start-Process "$legacyApp\unins000.exe" -Wait -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART' -ErrorAction SilentlyContinue }
    Remove-Item -Force $legacyShortcut -ErrorAction SilentlyContinue
    Remove-Item -Force (Join-Path $desktop "$legacyName.lnk") -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force $legacyKey -ErrorAction SilentlyContinue
    Remove-Item -Recurse -Force "HKCU:\Software\Classes\$legacyFileProgId" -ErrorAction SilentlyContinue
    if (Test-Path $openWith) { Remove-ItemProperty -Path $openWith -Name $legacyProgId -ErrorAction SilentlyContinue }
    foreach ($ext in '.md', '.markdown', '.txt', '.png', '.jpg', '.jpeg', '.gif', '.webp', '.bmp') {
        $key = "HKCU:\Software\Classes\$ext\OpenWithProgids"
        if (Test-Path $key) {
            Remove-ItemProperty -Path $key -Name $legacyFileProgId -ErrorAction SilentlyContinue
            Remove-ItemProperty -Path $key -Name "FlumenInstallerCheck$PID.File" -ErrorAction SilentlyContinue
        }
    }
}


if ($script:failures) {
    "check-installer: $script:failures failed, $script:passes passed. Logs in $Data"
    exit 1
}
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-installer: all $script:passes passed"
