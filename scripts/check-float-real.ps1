# Proves the floating companion with everything real: the global hotkey
# registered with Windows, the tray icon in the notification area, the
# foreground rules, and real clicks and a real drag on the icon.
#   pwsh -File scripts/check-float-real.ps1 [-Hotkey Ctrl+Alt+Shift+N]
#
# Not a standing gate. Like check-pages.ps1 it takes the foreground and
# sends real keys and clicks, so run it while nobody uses the PC. It runs
# for about 15 seconds.
#
# "The other app" is a plain window this script opens in its own process.
# It records every key it receives, and nothing else gets a key from here.
# Every key goes out only while the window it is meant for has the
# foreground, and every click only while the window under the point is the
# expected one. A refused guard sends nothing and fails that check. The
# cursor goes back where it was after every click and drag.
#
# The tray icon is clicked where Shell_NotifyIconGetRect puts it: on the
# taskbar, or, while Windows keeps it in the overflow area, on the overflow
# button and then on the icon inside the flyout. Only Explorer's own
# windows get those clicks. The tray menu is opened by posting the message
# the shell sends for a right-click to flumen.exe's tray window, and its
# Quit row is chosen with real keys.
#
# flumen.exe runs on its own data folder with --report-float, so the report
# lines arrive when it quits. Its windows are found by process id, never by
# title, because other checks may show their own icon at the same time.
#
# -Hotkey stores another hotkey first, through a replay of the settings
# recorder, as the run does by itself when Ctrl+Alt+N is held by another
# program.
param(
    [string]$Exe = 'target\release\flumen.exe',
    [string]$Data = (Join-Path ([IO.Path]::GetTempPath()) "flumen-check-float-real-$PID"),
    [string]$Hotkey
)

$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot -Parent)
cargo build --release -q -p flumen -p flumen-store --bins --examples
if ($LASTEXITCODE -ne 0) { throw 'build failed' }
$exePath = (Resolve-Path $Exe).Path
$examples = Join-Path (Split-Path $exePath -Parent) 'examples'
$utf8 = [Text.UTF8Encoding]::new($false)
. (Join-Path $PSScriptRoot 'win.ps1')
$null = [FlumenWin]::Monitors()

if (-not ('RealDesk' -as [type])) {
Add-Type -ReferencedAssemblies System.Collections.Concurrent, System.Threading, System.Threading.Thread, System.Runtime.InteropServices, System.Collections -TypeDefinition @'
using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class RealDesk {
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern uint SendInput(uint n, INPUT[] inputs, int size);
    [DllImport("user32.dll")] static extern bool GetCursorPos(out POINT p);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(POINT p);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint flags);
    [DllImport("user32.dll")] static extern short VkKeyScanW(char ch);
    [DllImport("user32.dll")] static extern int GetSystemMetrics(int i);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern IntPtr SendMessageTimeoutW(IntPtr h, uint m, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr result);
    [DllImport("user32.dll")] static extern int GetMenuItemCount(IntPtr m);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetMenuStringW(IntPtr m, uint item, StringBuilder s, int n, uint flags);
    [DllImport("user32.dll")] static extern uint GetMenuState(IntPtr m, uint item, uint flags);
    [DllImport("user32.dll")] static extern bool RegisterHotKey(IntPtr h, int id, uint mods, uint vk);
    [DllImport("user32.dll")] static extern bool UnregisterHotKey(IntPtr h, int id);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LASTINPUTINFO info);
    [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref NOTIFYICONIDENTIFIER id, out RECT r);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern ushort RegisterClassW(ref WNDCLASS c);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr CreateWindowExW(uint ex, string cls, string title, uint style, int x, int y, int w, int h, IntPtr parent, IntPtr menu, IntPtr inst, IntPtr param);
    [DllImport("user32.dll")] static extern IntPtr DefWindowProcW(IntPtr h, uint m, IntPtr w, IntPtr l);
    [DllImport("user32.dll")] static extern int GetMessageW(out MSG m, IntPtr h, uint min, uint max);
    [DllImport("user32.dll")] static extern bool TranslateMessage(ref MSG m);
    [DllImport("user32.dll")] static extern IntPtr DispatchMessageW(ref MSG m);
    [DllImport("user32.dll")] static extern void PostQuitMessage(int code);
    [DllImport("user32.dll")] static extern bool ShowWindow(IntPtr h, int cmd);
    [DllImport("user32.dll")] static extern IntPtr LoadCursorW(IntPtr inst, IntPtr name);
    [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern IntPtr GetModuleHandleW(string name);
    delegate bool EnumProc(IntPtr h, IntPtr l);
    delegate IntPtr WndProc(IntPtr h, uint m, IntPtr w, IntPtr l);

    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Explicit)] struct UNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public UNION u; }
    [StructLayout(LayoutKind.Sequential)] struct NOTIFYICONIDENTIFIER { public uint cbSize; public IntPtr hWnd; public uint uID; public Guid guidItem; }
    [StructLayout(LayoutKind.Sequential)] struct LASTINPUTINFO { public uint cbSize; public uint dwTime; }
    [StructLayout(LayoutKind.Sequential)] struct MSG { public IntPtr hwnd; public uint message; public IntPtr wParam, lParam; public uint time; public POINT pt; public uint priv; }
    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct WNDCLASS { public uint style; public WndProc proc; public int clsExtra, wndExtra; public IntPtr inst, icon, cursor, background; public string menu, name; }

    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowTextW(IntPtr h, StringBuilder s, int n);
    static string Describe(IntPtr h) {
        uint pid; GetWindowThreadProcessId(h, out pid);
        var t = new StringBuilder(256); GetWindowTextW(h, t, 256);
        return "pid " + pid + " " + ClassOf(h) + " [" + t + "]";
    }

    // The other app: a plain window on its own thread that records the
    // keys it receives.
    static readonly ConcurrentQueue<string> received = new ConcurrentQueue<string>();
    static readonly WndProc otherProc = OtherProc;
    static IntPtr other;
    static Thread otherThread;

    static IntPtr OtherProc(IntPtr h, uint m, IntPtr w, IntPtr l) {
        switch (m) {
            case 0x0100: received.Enqueue("keydown:" + w.ToInt64().ToString("x2")); break;
            case 0x0104: received.Enqueue("syskeydown:" + w.ToInt64().ToString("x2")); break;
            case 0x0102: received.Enqueue("char:" + (char)w.ToInt64()); break;
            case 0x0106: received.Enqueue("syschar:" + (char)w.ToInt64()); break;
            case 0x0002: PostQuitMessage(0); break;
        }
        return DefWindowProcW(h, m, w, l);
    }

    public static IntPtr StartOther(string title, int x, int y, int w, int h) {
        var ready = new ManualResetEventSlim(false);
        otherThread = new Thread(() => {
            var c = new WNDCLASS();
            c.proc = otherProc; c.inst = GetModuleHandleW(null); c.name = "FlumenCheckOtherApp";
            c.background = new IntPtr(5 + 1); c.cursor = LoadCursorW(IntPtr.Zero, new IntPtr(32512));
            RegisterClassW(ref c);
            const uint WS_OVERLAPPEDWINDOW = 0x00CF0000, WS_EX_TOPMOST = 0x8;
            other = CreateWindowExW(WS_EX_TOPMOST, "FlumenCheckOtherApp", title, WS_OVERLAPPEDWINDOW, x, y, w, h, IntPtr.Zero, IntPtr.Zero, c.inst, IntPtr.Zero);
            ShowWindow(other, 5);
            ready.Set();
            MSG msg;
            while (GetMessageW(out msg, IntPtr.Zero, 0, 0) > 0) { TranslateMessage(ref msg); DispatchMessageW(ref msg); }
        });
        otherThread.IsBackground = true;
        otherThread.SetApartmentState(ApartmentState.STA);
        otherThread.Start();
        ready.Wait(5000);
        return other;
    }

    public static string[] Received() { return received.ToArray(); }
    public static void Forget() { string s; while (received.TryDequeue(out s)) {} }
    public static void CloseOther() {
        if (other != IntPtr.Zero) PostMessageW(other, 0x0010, IntPtr.Zero, IntPtr.Zero);
        if (otherThread != null) otherThread.Join(3000);
        other = IntPtr.Zero;
    }

    // Seconds since the last input anyone gave this PC, this script's own
    // included.
    public static double IdleSeconds() {
        var i = new LASTINPUTINFO(); i.cbSize = (uint)Marshal.SizeOf(typeof(LASTINPUTINFO));
        GetLastInputInfo(ref i);
        return unchecked((uint)Environment.TickCount - i.dwTime) / 1000.0;
    }

    static void CheckForeground(IntPtr fg) {
        IntPtr now = GetForegroundWindow();
        if (now != fg) throw new InvalidOperationException("not sent: the foreground window is " + Describe(now) + ", not " + Describe(fg));
    }

    static INPUT Key(ushort vk, ushort scan, uint flags) {
        var i = new INPUT(); i.type = 1; i.u.ki.vk = vk; i.u.ki.scan = scan; i.u.ki.flags = flags; return i;
    }
    static void Send(INPUT[] inputs) { SendInput((uint)inputs.Length, inputs, Marshal.SizeOf(typeof(INPUT))); }
    static INPUT[] ChordInputs(ushort[] mods, ushort vk) {
        var list = new List<INPUT>();
        foreach (var m in mods) list.Add(Key(m, 0, 0));
        list.Add(Key(vk, 0, 0));
        list.Add(Key(vk, 0, 2));
        for (int i = mods.Length - 1; i >= 0; i--) list.Add(Key(mods[i], 0, 2));
        return list.ToArray();
    }

    // Sends the chord only while fg has the foreground. It never asks for
    // the foreground itself.
    public static void Chord(IntPtr fg, ushort[] mods, ushort vk) {
        CheckForeground(fg);
        Send(ChordInputs(mods, vk));
    }

    public static void Type(IntPtr fg, string s, int gapMs) {
        foreach (char ch in s) {
            CheckForeground(fg);
            short r = VkKeyScanW(ch);
            if (r == -1) Send(new INPUT[] { Key(0, ch, 4), Key(0, ch, 4 | 2) });
            else Send(ChordInputs((r & 0x100) != 0 ? new ushort[] { 0x10 } : new ushort[0], (ushort)(r & 0xff)));
            Thread.Sleep(gapMs);
        }
    }

    public static IntPtr RootAt(int x, int y) {
        POINT p = new POINT(); p.X = x; p.Y = y;
        return GetAncestor(WindowFromPoint(p), 2);
    }

    public static int[] Cursor() { POINT p; GetCursorPos(out p); return new int[] { p.X, p.Y }; }
    public static void MoveCursor(int x, int y) { SetCursorPos(x, y); }

    static void MoveTo(int x, int y) {
        int vx = GetSystemMetrics(76), vy = GetSystemMetrics(77), vw = GetSystemMetrics(78), vh = GetSystemMetrics(79);
        var i = new INPUT(); i.type = 0;
        i.u.mi.dx = (int)(((long)(x - vx) * 65536 + 32768) / vw);
        i.u.mi.dy = (int)(((long)(y - vy) * 65536 + 32768) / vh);
        i.u.mi.flags = 0x0001 | 0x8000 | 0x4000;
        Send(new INPUT[] { i });
    }

    static void Button(uint flags) { var i = new INPUT(); i.type = 0; i.u.mi.flags = flags; Send(new INPUT[] { i }); }

    // Presses the left button at the first screen point, moves through the
    // rest with SendInput, and releases. The button goes down only when fg
    // has the foreground, unless fg is zero, and the root window under the
    // point is under, and
    // a move goes out only while fg keeps the foreground; a refusal
    // releases the button and throws. pauseMs waits after the first move,
    // for a drag the app starts there. Returns the cursor after each point.
    // The cursor goes back where it was.
    public static int[] Press(IntPtr fg, IntPtr under, int[] pts, int stepMs, int pauseMs) {
        POINT saved; GetCursorPos(out saved);
        var seen = new List<int>();
        bool down = false;
        try {
            SetCursorPos(pts[0], pts[1]);
            Thread.Sleep(40);
            if (fg != IntPtr.Zero) CheckForeground(fg);
            IntPtr at = RootAt(pts[0], pts[1]);
            if (at != under) throw new InvalidOperationException("not sent: " + pts[0] + "," + pts[1] + " is over " + Describe(at) + ", not " + Describe(under));
            Button(0x0002); down = true;
            seen.AddRange(Cursor());
            for (int i = 2; i < pts.Length; i += 2) {
                Thread.Sleep(i == 4 ? pauseMs : stepMs);
                if (fg != IntPtr.Zero) CheckForeground(fg);
                MoveTo(pts[i], pts[i + 1]);
                Thread.Sleep(5);
                seen.AddRange(Cursor());
            }
            Thread.Sleep(Math.Max(stepMs, 40));
            Button(0x0004); down = false;
            Thread.Sleep(40);
            return seen.ToArray();
        } finally {
            if (down) Button(0x0004);
            SetCursorPos(saved.X, saved.Y);
        }
    }

    // Puts one of the process's own windows at the top of the topmost
    // band without activating it, when another check's icon covers it.
    public static void Raise(IntPtr h) { SetWindowPos(h, new IntPtr(-1), 0, 0, 0, 0, 0x1 | 0x2 | 0x10); }

    public static uint PidOf(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return p; }

    public static string ClassOf(IntPtr h) { var s = new StringBuilder(256); GetClassNameW(h, s, 256); return s.ToString(); }

    // Every top-level window of the process with the class, shown or not.
    public static IntPtr[] WindowsOfClass(uint pid, string cls) {
        var list = new List<IntPtr>();
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            if (p == pid && ClassOf(h) == cls) list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }

    public static IntPtr ShownOfClass(string cls) {
        IntPtr found = IntPtr.Zero;
        EnumWindows((h, l) => {
            if (found == IntPtr.Zero && IsWindowVisible(h) && ClassOf(h) == cls) found = h;
            return true;
        }, IntPtr.Zero);
        return found;
    }

    public static int[] Rect(IntPtr h) { RECT r; GetWindowRect(h, out r); return new int[] { r.L, r.T, r.R - r.L, r.B - r.T }; }

    // Where the shell shows the notification icon (hwnd, id), as
    // [x, y, w, h], or null when it holds no such icon.
    public static int[] TrayRect(IntPtr h, uint id) {
        var n = new NOTIFYICONIDENTIFIER(); n.cbSize = (uint)Marshal.SizeOf(typeof(NOTIFYICONIDENTIFIER)); n.hWnd = h; n.uID = id;
        RECT r;
        if (Shell_NotifyIconGetRect(ref n, out r) != 0) return null;
        return new int[] { r.L, r.T, r.R - r.L, r.B - r.T };
    }

    // What the shell posts to the icon's window when the user clicks it.
    public static bool PostTrayMouse(IntPtr h, uint id, uint mouseMessage) {
        return PostMessageW(h, 6002, new IntPtr(id), new IntPtr(mouseMessage));
    }

    // The open popup menu of the process: each row's text, with a leading
    // "*" on the highlighted one.
    public static string[] OpenMenu(uint pid) {
        var rows = new List<string>();
        foreach (var h in WindowsOfClass(pid, "#32768")) {
            if (!IsWindowVisible(h)) continue;
            IntPtr menu;
            SendMessageTimeoutW(h, 0x01E1, IntPtr.Zero, IntPtr.Zero, 0x2, 1000, out menu);
            if (menu == IntPtr.Zero) continue;
            int n = GetMenuItemCount(menu);
            for (uint i = 0; i < n; i++) {
                var s = new StringBuilder(128); GetMenuStringW(menu, i, s, 128, 0x400);
                bool lit = (GetMenuState(menu, i, 0x400) & 0x80) != 0;
                rows.Add((lit ? "*" : "") + s.ToString());
            }
        }
        return rows.ToArray();
    }

    // Whether any program could register the hotkey now. Holds it for no
    // longer than the call.
    public static bool HotkeyFree(uint mods, uint vk) {
        if (!RegisterHotKey(IntPtr.Zero, 0xBEEF, mods | 0x4000, vk)) return false;
        UnregisterHotKey(IntPtr.Zero, 0xBEEF);
        return true;
    }
}
'@
}

$script:failures = 0; $script:passes = 0; $script:notRun = 0; $script:refused = 0
function Check([bool]$ok, [string]$what) {
    if ($ok) { "PASS $what"; $script:passes++ } else { "FAIL $what"; $script:failures++ }
}
function Skip-Check([string]$what, [string]$why) { "NOT RUN $what`: $why"; $script:notRun++ }
# Runs one numbered check. A guard that refused, or anything that threw,
# fails it and the run goes on.
function Step([string]$name, [scriptblock]$body) {
    "== $name"
    try { . $body } catch {
        $message = $_.Exception.Message
        if ($message -like '*not sent:*') { $script:refused++ }
        Check $false "$name stopped: $message"
    }
}
function Wait-For([scriptblock]$cond, [int]$ms = 3000) {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $ms) { if (& $cond) { return $true }; Start-Sleep -Milliseconds 25 }
    [bool](& $cond)
}
function Fg { [FlumenWin]::GetForegroundWindow() }
function Show-Fg { [FlumenWin]::Describe((Fg)) }
function Inside([int[]]$inner, [int[]]$outer) {
    $inner[0] -ge $outer[0] -and $inner[1] -ge $outer[1] -and
    $inner[0] + $inner[2] -le $outer[0] + $outer[2] -and $inner[1] + $inner[3] -le $outer[1] + $outer[3]
}
function Center($h) { $r = [FlumenWin]::OuterRect($h); @([int]($r[0] + $r[2] / 2), [int]($r[1] + $r[3] / 2)) }

$mods = @{ Ctrl = 2; Alt = 1; Shift = 4; Win = 8 }
$vks = @{ Ctrl = 0x11; Alt = 0x12; Shift = 0x10; Win = 0x5B }
# A hotkey as the model writes it, such as Ctrl+Alt+N, for RegisterHotKey,
# for SendInput, and for the replay's key step.
function Parse-Hotkey([string]$text) {
    $parts = $text -split '\+'
    $key = $parts[-1]
    $vk = if ($script:VkNames.ContainsKey($key)) { $script:VkNames[$key] } else { [int][char]$key.ToUpper() }
    [pscustomobject]@{
        Text = $text
        Mods = [uint32](($parts[0..($parts.Count - 2)] | ForEach-Object { $mods[$_] } | Measure-Object -Sum).Sum)
        Vk = [uint16]$vk
        Keys = [uint16[]]@($parts[0..($parts.Count - 2)] | ForEach-Object { $vks[$_] })
        Replay = ($parts | ForEach-Object { $_.ToLower() }) -join '-'
    }
}

function Get-Dump([string]$dir) {
    $dump = & "$examples\dump.exe" $dir 2>$null
    if ($LASTEXITCODE -ne 0) { throw "dump failed on $dir" }
    @($dump)
}
function Unquote([string]$s) { $s -replace '\\n', "`n" -replace '\\"', '"' -replace '\\\\', '\' }
function Read-Captures([string[]]$dump) {
    $q = '"((?:[^"\\]|\\.)*)"'
    $inside = $false
    @(foreach ($line in $dump) {
            if ($line -match '^space "Inbox" inbox captures=\d+$') { $inside = $true; continue }
            if (-not $inside) { continue }
            if ($line -match "^\w+ \[[^\]]*\] $q captured \d+$") { Unquote $Matches[1] }
            elseif ($line -notmatch "^\w+ \[[^\]]*\] $q$") { $inside = $false }
        })
}

# Starts flumen.exe on a replay, for the steps that only set things up or
# look, never for a real-input check. It takes no foreground.
function Invoke-Replay([string]$dir, [string]$name, [object[]]$steps) {
    $t = 0
    $timed = foreach ($s in $steps) { if ($s.Contains('pause')) { $t += $s.pause; continue }; $s.at = $t; $t += 150; $s }
    $path = Join-Path $Data "$name.json"
    [IO.File]::WriteAllText($path, (ConvertTo-Json -InputObject @($timed) -Depth 6 -Compress), $utf8)
    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--data-dir', $dir, '--no-activate', '--replay', $path, '--report-float')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $psi.UseShellExecute = $false
    $psi.StandardOutputEncoding = $utf8
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync(); $err = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit(20000)) { $p.Kill(); $p.WaitForExit() }
    [pscustomobject]@{ ExitCode = $p.ExitCode; Lines = @($out.Result -split "`r?`n" | Where-Object { $_ }); Stderr = $err.Result.Trim() }
}

function Stop-Ours {
    Get-Process flumen -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -like "*$Data*" } | ForEach-Object {
        "killed flumen.exe $($_.Id), left running"
        Stop-Process -Id $_.Id -Force
    }
}

Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
$dir = Join-Path $Data 'real'
New-Item -ItemType Directory -Force $dir | Out-Null
$primary = [FlumenWin]::Monitors() | Where-Object Primary
"primary $($primary.Device) work $($primary.Work -join ',') dpi $($primary.Dpi)"
"idle before the run: $([math]::Round([RealDesk]::IdleSeconds(), 1)) s since the last input"
$others = @(Get-Process flumen -ErrorAction SilentlyContinue)
"flumen.exe already running: $(if ($others) { ($others | ForEach-Object { "$($_.Id) $($_.Path)" }) -join '; ' } else { 'none' })"

$flumen = $null; $other = [IntPtr]::Zero
$thoughts = [ordered]@{ hotkey = 'thought from the hotkey'; click = 'thought from the icon'; away = 'thought before clicking away'; drag = 'thought after the drag' }
try {
    "== 2. the hotkey is free"
    $default = Parse-Hotkey 'Ctrl+Alt+N'
    $defaultFree = [RealDesk]::HotkeyFree($default.Mods, $default.Vk)
    "Ctrl+Alt+N can be registered by a program now: $defaultFree"
    $chosen = if ($Hotkey) { Parse-Hotkey $Hotkey } elseif ($defaultFree) { $default } else {
        @('Ctrl+Alt+Shift+N', 'Ctrl+Alt+Shift+F9') | ForEach-Object { Parse-Hotkey $_ } | Where-Object { [RealDesk]::HotkeyFree($_.Mods, $_.Vk) } | Select-Object -First 1
    }
    if (-not $chosen) { throw 'Ctrl+Alt+N and both fallbacks are held by other programs' }
    if ($chosen.Text -ne 'Ctrl+Alt+N') {
        "using $($chosen.Text): $(if ($Hotkey) { '-Hotkey asked for it' } else { 'another program holds Ctrl+Alt+N' })"
        $seed = Invoke-Replay $dir 'seed-hotkey' @(
            @{ wait = 'float-icon'; window = 'icon' }, @{ click = 'rail-gear' }, @{ wait = 'settings-companion' },
            @{ click = 'settings-hotkey' }, @{ key = $chosen.Replay }, @{ pause = 400 }, @{ quit = $true })
        $stored = @(Get-Dump $dir | Where-Object { $_ -like 'companion *' })
        Check ($seed.ExitCode -eq 0 -and $stored -contains "companion on icon shown hotkey $($chosen.Text)") "a replay of the settings recorder stored $($chosen.Text) (exit $($seed.ExitCode), $($stored -join ' | ')) $($seed.Stderr)"
    }

    $work = $primary.Work
    $other = [RealDesk]::StartOther('check-float-real other app', $work[0] + 40, $work[1] + 40, 440, 260)
    if ($other -eq [IntPtr]::Zero) { throw 'the other app''s window did not open' }

    $psi = [Diagnostics.ProcessStartInfo]::new($exePath)
    foreach ($a in @('--data-dir', $dir, '--report-float')) { $psi.ArgumentList.Add($a) }
    $psi.RedirectStandardOutput = $true; $psi.RedirectStandardError = $true; $psi.UseShellExecute = $false
    $psi.StandardOutputEncoding = $utf8
    $flumen = [Diagnostics.Process]::Start($psi)
    $flumenOut = $flumen.StandardOutput.ReadToEndAsync(); $flumenErr = $flumen.StandardError.ReadToEndAsync()
    $fid = [uint32]$flumen.Id
    $main = Wait-Window -ProcessId $fid
    $icon = Wait-Window -ProcessId $fid -Tool
    "flumen.exe ${fid}: main $main, icon $icon at $([FlumenWin]::OuterRect($icon) -join ',')"
    # The bar's window: the tool window that isn't the icon, which a hover
    # label or a running timer can make wider than it is tall.
    function Get-Popup { @([FlumenWin]::ToolWindowsOf($fid)) | Where-Object { $_ -ne $icon } | Select-Object -First 1 }
    $iconShown = { @([FlumenWin]::ToolWindowsOf($fid)) -contains $icon }

    # The other app gets the foreground by asking, or else by a click on it.
    function Set-Other {
        if ((Fg) -eq $other) { return }
        [FlumenWin]::Focus($other)
        if ((Fg) -ne $other) {
            $c = Center $other
            $null = [RealDesk]::Press((Fg), $other, @($c[0], $c[1]), 0, 0)
            $null = Wait-For { (Fg) -eq $other } 1000
            'the other app took the foreground by a click on it'
        }
        if ((Fg) -ne $other) { throw "not sent: the other app did not get the foreground, $(Show-Fg) has it" }
    }
    # A click on the icon's centre while the other app has the foreground.
    function Click-Icon {
        $c = Center $icon
        if ([RealDesk]::RootAt($c[0], $c[1]) -ne $icon) { [RealDesk]::Raise($icon); $null = Wait-For { [RealDesk]::RootAt($c[0], $c[1]) -eq $icon } 2000 }
        $null = [RealDesk]::Press($other, $icon, @($c[0], $c[1]), 30, 0)
    }
    # Watches the foreground until the popup has it, and says whether the
    # icon ever had it meanwhile.
    function Wait-PopupForeground {
        Wait-For { if ((Fg) -eq $icon) { $script:iconHadFg = $true }; $p = Get-Popup; $p -and (Fg) -eq $p } 2500
    }
    # Esc or Enter saves, gives the foreground back at once, and the bar's
    # confirmation goes by itself in under two seconds.
    function Escape-Popup([string]$what, [uint16]$vk = 0x1B, [string]$key = 'Esc') {
        $popup = Get-Popup
        [RealDesk]::Chord($popup, [uint16[]]@(), $vk)
        $fgBack = Wait-For { (Fg) -eq $other } 1000
        $back = Wait-For { -not (Get-Popup) -and (Fg) -eq $other } 2500
        Check ($fgBack -and $back) "$what`: $key saved, gave the foreground back to the other app at once, and the bar's confirmation closed (popup open: $([bool](Get-Popup)), foreground $(Show-Fg))"
    }
    $null = Wait-For { & $iconShown } 3000
    Start-Sleep -Milliseconds 400
    Check (-not [RealDesk]::HotkeyFree($chosen.Mods, $chosen.Vk)) "while flumen.exe runs, no other program can register $($chosen.Text): the app holds it"

    Step '1. the hotkey from another app' {
        Set-Other
        [RealDesk]::Forget()
        [RealDesk]::Chord($other, $chosen.Keys, $chosen.Vk)
        $opened = Wait-For { $p = Get-Popup; $p -and (Fg) -eq $p } 2500
        $popup = Get-Popup
        Check $opened "$($chosen.Text) sent to the other app opened the popup with the foreground (popup $popup, foreground $(Show-Fg))"
        if ($popup) { $script:popupEx = [long][FlumenWin]::ExStyle($popup) -band 0xFFFFFFFFL }
        if ($opened) {
            [RealDesk]::Type($popup, $thoughts.hotkey, 12)
            Start-Sleep -Milliseconds 150
            Escape-Popup 'after the hotkey' 0x0D 'Enter'
        }
        $got = [RealDesk]::Received()
        Check (-not ($got | Where-Object { $_ -like '*char:*' -or $_ -like '*keydown:4e' }))"the other app received none of the typed keys, only: $($got -join ' ')"
    }

    Step '3. a real click on the icon' {
        Set-Other
        [RealDesk]::Forget()
        $script:iconHadFg = $false
        Click-Icon
        $opened = Wait-PopupForeground
        Check ($opened -and -not $script:iconHadFg) "a click on the icon opened the popup with the foreground, and the icon never had it (icon had it: $script:iconHadFg, foreground $(Show-Fg))"
        if ($opened) {
            [RealDesk]::Type((Get-Popup), $thoughts.click, 12)
            Start-Sleep -Milliseconds 150
            Escape-Popup 'after the click'
        }
        Check (-not ([RealDesk]::Received() | Where-Object { $_ -like '*char:*' })) "the other app received none of the typed keys ($([RealDesk]::Received() -join ' '))"
    }

    Step '4. a real click away' {
        Set-Other
        [RealDesk]::Chord($other, $chosen.Keys, $chosen.Vk)
        $opened = Wait-For { $p = Get-Popup; $p -and (Fg) -eq $p } 2500
        $popup = Get-Popup
        Check $opened "the popup opened with the foreground again (foreground $(Show-Fg))"
        if ($opened) {
            [RealDesk]::Type($popup, $thoughts.away, 12)
            Start-Sleep -Milliseconds 150
            $c = Center $other
            $null = [RealDesk]::Press($popup, $other, @($c[0], $c[1]), 30, 0)
            $closed = Wait-For { -not (Get-Popup) -and (Fg) -eq $other } 2500
            Check $closed "a click on the other app closed the popup and left the foreground there (popup open: $([bool](Get-Popup)), foreground $(Show-Fg))"
        }
    }

    Step '5. a real drag' {
        Set-Other
        $before = [FlumenWin]::OuterRect($icon)
        $c = Center $icon
        if ([RealDesk]::RootAt($c[0], $c[1]) -ne $icon) { [RealDesk]::Raise($icon); $null = Wait-For { [RealDesk]::RootAt($c[0], $c[1]) -eq $icon } 2000 }
        # 8 px starts the drag, past the app's 4 logical px, then 120 more
        # up, where the icon then stays.
        $points = @($c[0], $c[1], $c[0], ($c[1] - 8)) + @(1..10 | ForEach-Object { $c[0], ($c[1] - 8 - 12 * $_) })
        $seen = [RealDesk]::Press($other, $icon, $points, 25, 250)
        $null = Wait-For { (Fg) -eq $other } 500
        Start-Sleep -Milliseconds 600
        $after = [FlumenWin]::OuterRect($icon)
        $cursorAfterStart = $seen[3]; $cursorEnd = $seen[-1]
        $dx = $after[0] - $before[0]; $dy = $after[1] - $before[1]
        "cursor y: pressed $($seen[1]), drag started at $cursorAfterStart, released at $cursorEnd; icon $($before -join ',') -> $($after -join ',')"
        Check ($dy -eq ($cursorEnd - $cursorAfterStart) -and $dy -eq -120 -and $dx -eq 0) "the icon moved up by the 120 px the cursor went after the drag started, and stayed where it was let go (moved $dx,$dy)"
        Check ((Fg) -eq $other) "the foreground stayed with the other app through the drag ($(Show-Fg))"
        $script:dragged = $after
        $script:iconHadFg = $false
        Click-Icon
        $opened = Wait-PopupForeground
        Check ($opened -and -not $script:iconHadFg) "a click on the icon after the drag still opens the popup with the foreground ($(Show-Fg))"
        if ($opened) {
            [RealDesk]::Type((Get-Popup), $thoughts.drag, 12)
            Start-Sleep -Milliseconds 150
            Escape-Popup 'after the drag'
        }
    }

    Step '6. the real tray icon' {
        $trayWindows = @([RealDesk]::WindowsOfClass($fid, 'tray_icon_app'))
        $script:tray = $null
        foreach ($h in $trayWindows) { foreach ($id in 1..8) { if (-not $script:tray) { $r = [RealDesk]::TrayRect($h, [uint32]$id); if ($r) { $script:tray = [pscustomobject]@{ Hwnd = $h; Id = [uint32]$id; Rect = $r } } } } }
        Check ([bool]$script:tray) "the shell holds the process's notification icon ($($trayWindows.Count) tray window(s); Shell_NotifyIconGetRect $(if ($script:tray) { "id $($script:tray.Id) at $($script:tray.Rect -join ',')" } else { 'found none' }))"
        if ($script:tray) {
            $taskbar = [RealDesk]::ShownOfClass('Shell_TrayWnd')
            $screen = $primary.Bounds
            $explorer = @(Get-Process explorer -ErrorAction SilentlyContinue | ForEach-Object { [uint32]$_.Id })
            function Tray-Spot {
                $r = [RealDesk]::TrayRect($script:tray.Hwnd, $script:tray.Id)
                $c = @([int]($r[0] + $r[2] / 2), [int]($r[1] + $r[3] / 2))
                $root = [RealDesk]::RootAt($c[0], $c[1])
                [pscustomobject]@{
                    Rect = $r; Center = $c; Root = $root; Text = "$($r -join ',') over $([RealDesk]::ClassOf($root))"
                    Clickable = (Inside $r $screen) -and (Inside $r ([RealDesk]::Rect($root))) -and $explorer -contains [RealDesk]::PidOf($root)
                }
            }
            # Clicks where the shell says the icon is until the companion
            # icon shows or hides. While the icon sits in the overflow area
            # the shell names the overflow button, and once that opens, the
            # icon inside it. An auto-hidden taskbar slides in first, as it
            # does when a person's cursor reaches the screen's edge.
            function Click-Tray {
                $was = & $iconShown
                for ($n = 0; $n -lt 3; $n++) {
                    $spot = Tray-Spot
                    if (-not (Inside $spot.Rect $screen) -and (Inside $spot.Rect ([RealDesk]::Rect($taskbar)))) {
                        [RealDesk]::MoveCursor($spot.Center[0], ($screen[1] + $screen[3] - 1))
                        $null = Wait-For { (Inside (Tray-Spot).Rect $screen) } 2000
                        Start-Sleep -Milliseconds 300
                        $spot = Tray-Spot
                    }
                    Start-Sleep -Milliseconds 200
                    $again = Tray-Spot
                    if (-not $spot.Clickable -or $again.Text -ne $spot.Text) { throw "not sent: the shell's rect for the icon is not a still, visible place in Explorer ($($spot.Text), then $($again.Text))" }
                    $null = [RealDesk]::Press([IntPtr]::Zero, $spot.Root, $spot.Center, 30, 0)
                    $script:trayClicks.Add($spot.Text)
                    if (Wait-For { (& $iconShown) -ne $was } 1200) { return $true }
                }
                $false
            }
            "the shell puts the tray icon at $((Tray-Spot).Text); the taskbar is at $([RealDesk]::Rect($taskbar) -join ',')"
            $saved = [RealDesk]::Cursor()
            $script:trayClicks = [Collections.Generic.List[string]]::new()
            try {
                $hidden = Click-Tray
                $hidden = $hidden -and -not (& $iconShown)
                $shown = $hidden -and (Click-Tray) -and (& $iconShown)
                Check ($hidden -and $shown) "a real left click on the tray icon hid the companion icon, and a second showed it (hidden $hidden, shown $shown; clicked $($script:trayClicks -join '; '))"
            } finally { [RealDesk]::MoveCursor($saved[0], $saved[1]) }
        }
    }

    Step '8. out of the taskbar and Alt+Tab' {
        $iconEx = [long][FlumenWin]::ExStyle($icon) -band 0xFFFFFFFFL
        foreach ($w in @(@('icon', $iconEx), @('popup', $script:popupEx))) {
            if ($null -eq $w[1]) { Skip-Check "the $($w[0]) is a tool window" 'it never opened'; continue }
            Check (($w[1] -band 0x80) -and -not ($w[1] -band 0x40000)) ('the {0} has WS_EX_TOOLWINDOW and not WS_EX_APPWINDOW (ex-style 0x{1:x})' -f $w[0], $w[1])
        }
        Skip-Check 'neither shows a taskbar button or an Alt+Tab entry' 'looking at the taskbar and Alt+Tab is left for a person'
    }

    Step '7. close to the tray, and a real second launch' {
        if ((Fg) -ne $main) {
            [FlumenWin]::Focus($main)
            if ((Fg) -ne $main) {
                # The drawn title bar's drag area: a click there only activates.
                $cr = [FlumenWin]::ClientRect($main)
                $null = [RealDesk]::Press((Fg), $main, @(($cr[0] + [int]($cr[2] / 2)), ($cr[1] + [int](16 * $primary.Dpi / 96))), 0, 0)
                $null = Wait-For { (Fg) -eq $main } 1000
                'the main window took the foreground by a click on its title bar'
            }
        }
        [RealDesk]::Chord($main, [uint16[]]@(0x12), [uint16]0x73)
        $hidden = Wait-For { @([FlumenWin]::WindowsOf($fid)).Count -eq 0 } 2500
        Check ($hidden -and -not $flumen.HasExited) "a real Alt+F4 on the main window left the process running with no shown main window (shown: $(@([FlumenWin]::WindowsOf($fid)).Count), exited: $($flumen.HasExited))"
        # The script's own window has the foreground when it launches, as
        # Explorer does for a person's launch.
        Set-Other
        $psi2 = [Diagnostics.ProcessStartInfo]::new($exePath)
        foreach ($a in @('--data-dir', $dir)) { $psi2.ArgumentList.Add($a) }
        $psi2.RedirectStandardOutput = $true; $psi2.UseShellExecute = $false
        $second = [Diagnostics.Process]::Start($psi2)
        $secondOut = $second.StandardOutput.ReadToEndAsync()
        $exited = $second.WaitForExit(5000)
        if (-not $exited) { $second.Kill(); $second.WaitForExit() }
        Check ($exited -and $second.ExitCode -eq 0 -and $secondOut.Result.Trim() -eq 'flumen: second-launch woke=true') "a second flumen.exe on the same data folder exited 0 ($($second.ExitCode): $($secondOut.Result.Trim()))"
        $back = Wait-For { @([FlumenWin]::WindowsOf($fid)) -contains $main -and (Fg) -eq $main } 3000
        Check $back "the first one's main window shows again and is the foreground window ($(Show-Fg))"
    }

    Step '9. quit from the tray menu' {
        if (-not $script:tray) { throw 'no tray icon to open the menu from' }
        $null = [RealDesk]::PostTrayMouse($script:tray.Hwnd, $script:tray.Id, 0x0205)
        $menuUp = Wait-For { @([RealDesk]::OpenMenu($fid)).Count -gt 0 } 2000
        $rows = @([RealDesk]::OpenMenu($fid))
        Check ($menuUp -and ($rows -replace '^\*') -join '|' -eq 'Hide companion|Quick capture|Open Flumen|Quit Flumen') "the shell's right-click message opened the tray menu: $($rows -join ' | ')"
        $menuFg = Fg
        if ($menuUp -and [RealDesk]::ClassOf($menuFg) -eq 'tray_icon_app') {
            [RealDesk]::Chord($menuFg, [uint16[]]@(), [uint16]0x26)
            $lit = Wait-For { @([RealDesk]::OpenMenu($fid)) -contains '*Quit Flumen' } 1000
            $rows = @([RealDesk]::OpenMenu($fid))
            if ($lit) { [RealDesk]::Chord($menuFg, [uint16[]]@(), [uint16]0x0D) } else { [RealDesk]::Chord($menuFg, [uint16[]]@(), [uint16]0x1B) }
            Check $lit "Up picked Quit Flumen in the real menu, and Enter chose it (after Up: $($rows -join ' | '))"
        } else {
            Check $false "the menu did not get the foreground, so no key went to it (foreground $(Show-Fg))"
        }
        $quit = $flumen.WaitForExit(8000)
        Check ($quit -and $flumen.ExitCode -eq 0) "the tray menu's Quit ended flumen.exe with exit code 0 (exited $quit, code $(if ($quit) { $flumen.ExitCode }))"
    }
} finally {
    if ($flumen -and -not $flumen.HasExited) {
        "flumen.exe did not quit by itself"
        Stop-Process -Id $flumen.Id -Force; $flumen.WaitForExit()
    }
    Stop-Ours
    [RealDesk]::CloseOther()
}

"== after the run"
if ($flumen) {
    $lines = @($flumenOut.Result -split "`r?`n" | Where-Object { $_ -like 'float*' })
    $lines | ForEach-Object { "  $_" }
    $stderr = $flumenErr.Result.Trim()
    if ($stderr) { "  stderr: $stderr" }
    $events = @($lines | ForEach-Object { if ($_ -match '^float-event kind=(\S+) ') { $Matches[1] } })
    $last = $lines | Where-Object { $_ -like 'float snapshot=*' } | Select-Object -Last 1
    Check ($last -match "tray=on hotkey=$([regex]::Escape($chosen.Text)) hotkey-status=active") "the report has the real tray and the real hotkey active ($last)"
    Check (($events | Where-Object { $_ -ne 'companion-changed' } | Select-Object -First 1) -eq 'hotkey')"the report shows the hotkey event: $($events -join ' ')"
    $returned = @($lines | Where-Object { $_ -like 'float-foreground action=returned*' })
    Check ($returned.Count -eq 3 -and -not ($returned | Where-Object { $_ -notlike '*ok=true*' })) "the foreground was given back after Enter and each Esc, and Windows agreed ($($returned.Count) returned lines, all ok=true)"
    Check (@($lines | Where-Object { $_ -like 'float-foreground action=left*' }).Count -eq 1 -and $events -contains 'dismiss-away') 'the click away left the foreground where the user put it (dismiss-away, action=left)'
    Check (@($lines | Where-Object { $_ -like 'float-ignored*' }).Count -eq 0) 'the controller ignored no event'
    if ($script:trayClicks) { Check (@($events | Where-Object { $_ -eq 'tray-click' }).Count -eq 2) "the report has two tray-click events ($(@($events | Where-Object { $_ -eq 'tray-click' }).Count))" }
    Check ($events -contains 'drag-ended' -and $events -contains 'close-main' -and $events -contains 'second-launch' -and $events[-1] -eq 'tray-menu-quit') 'the report has the drag, the close, the second launch, and the tray Quit'

    $dump = Get-Dump $dir
    $captures = Read-Captures $dump
    foreach ($k in $thoughts.Keys) { Check ($captures -ccontains $thoughts[$k]) "the Inbox holds the $k thought `"$($thoughts[$k])`"" }
    $places = @($dump | Where-Object { $_ -like 'icon-place *' })
    Check ($places.Count -eq 1) "the dump gained an icon-place line ($($places -join ' | '))"

    $tray = $script:tray
    Check (-not $tray -or -not [RealDesk]::TrayRect($tray.Hwnd, $tray.Id)) 'after the quit the shell holds no notification icon of the process'
    Check ([RealDesk]::HotkeyFree($chosen.Mods, $chosen.Vk)) "after the quit $($chosen.Text) is free again"
    Check (-not (Get-Process flumen -ErrorAction SilentlyContinue | Where-Object { $_.CommandLine -like "*$Data*" })) 'no flumen.exe of this run is left'

    if ($script:dragged) {
        $restart = Invoke-Replay $dir 'restart' @(@{ wait = 'float-icon'; window = 'icon' }, @{ pause = 500 }, @{ quit = $true })
        $at = $restart.Lines | Where-Object { $_ -like 'float-icon *' } | Select-Object -Last 1
        $want = "rect=$($script:dragged -join ',')"
        Check ($restart.ExitCode -eq 0 -and $at -like "*$want *") "a restart opens the icon where it was dragged, $want ($at)"
    }
}

"guards refused: $script:refused; idle at the end: $([math]::Round([RealDesk]::IdleSeconds(), 1)) s"
$summary = "$script:passes passed, $script:failures failed, $script:notRun not run"
if ($script:failures -gt 0) { "check-float-real failed: $summary (data kept in $Data)"; exit 1 }
Remove-Item -Recurse -Force $Data -ErrorAction SilentlyContinue
"check-float-real passed: $summary"
