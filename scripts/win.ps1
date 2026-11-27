# Dot-source this file to drive and capture one native window from PowerShell.
#   . .\scripts\win.ps1
#   $h = Wait-Window -ProcessId $p.Id
#   Save-WindowShot $h out\shot.png
#   Send-Text $h "hello"; Send-Key $h 'Ctrl+A'; Click-Client $h 100 200
#   Send-Wheel $h 400 300 3; Send-WheelRun $h 400 300 200 4; Send-WheelRun $h 400 300 -8 300 -Ctrl
#   Resize-Window $h $p.Id 800 600
#
# Someone may be using this desktop. Every input function brings $h forward
# and throws, sending nothing, unless $h is the foreground window and owns
# the point under the mouse. Text is checked again before each character.
# Screenshots use PrintWindow, so they hold only $h's pixels even when
# another window covers it. Resize-Window sends no input. It changes only a
# window that belongs to the given process, and leaves the foreground alone.

# The dump and the app print UTF-8. Without this a console on another
# code page garbles the seeded text, and byte offsets into it land wrong.
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

Add-Type -AssemblyName System.Drawing.Common, System.Drawing.Primitives
if (-not ('FlumenWin' -as [type])) {
Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Collections, System.Threading.Thread, System.Runtime.InteropServices, System.Linq, System.Private.Windows.GdiPlus, System.Private.Windows.Core, System.ComponentModel.Primitives, System.Diagnostics.Process -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public static class FlumenWin {
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr v);
    [DllImport("user32.dll")] static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr l);
    [DllImport("user32.dll")] static extern bool GetClientRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern bool ClientToScreen(IntPtr h, ref POINT p);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out RECT r);
    [DllImport("user32.dll")] static extern int GetWindowLong(IntPtr h, int i);
    [DllImport("user32.dll")] static extern uint GetDpiForWindow(IntPtr h);
    [DllImport("user32.dll")] static extern uint SendInput(uint n, INPUT[] inputs, int size);
    [DllImport("user32.dll")] static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
    [DllImport("user32.dll")] static extern bool PrintWindow(IntPtr h, IntPtr hdc, uint flags);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(POINT p);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint flags);
    [DllImport("user32.dll")] static extern bool IsWindow(IntPtr h);
    [DllImport("user32.dll")] static extern short VkKeyScanW(char ch);
    [DllImport("user32.dll")] static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
    delegate bool EnumProc(IntPtr h, IntPtr l);

    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Explicit)] struct UNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public UNION u; }

    const uint PW_RENDERFULLCONTENT = 2;
    const uint GA_ROOT = 2;

    static FlumenWin() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }

    const int WS_EX_TOOLWINDOW = 0x80;

    // The process's shown top-level windows with a size, top of the z-order
    // first. Tool windows, such as the floating icon and popup, are left
    // out, so a lookup of the main window never returns one.
    public static IntPtr[] WindowsOf(uint pid) { return Shown(pid, false); }

    // The process's shown tool windows, top of the z-order first.
    public static IntPtr[] ToolWindowsOf(uint pid) { return Shown(pid, true); }

    static IntPtr[] Shown(uint pid, bool tool) {
        var list = new System.Collections.Generic.List<IntPtr>();
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            RECT r; GetWindowRect(h, out r);
            bool isTool = (GetWindowLong(h, -20) & WS_EX_TOOLWINDOW) != 0;
            if (p == pid && isTool == tool && IsWindowVisible(h) && r.R - r.L > 0 && r.B - r.T > 0) list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }

    [DllImport("user32.dll")] static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr clip, MonitorProc cb, IntPtr l);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern bool GetMonitorInfoW(IntPtr m, ref MONITORINFOEX info);
    [DllImport("user32.dll")] static extern IntPtr MonitorFromWindow(IntPtr h, uint flags);
    [DllImport("shcore.dll")] static extern int GetDpiForMonitor(IntPtr m, int type, out uint x, out uint y);
    delegate bool MonitorProc(IntPtr m, IntPtr hdc, ref RECT r, IntPtr l);

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    struct MONITORINFOEX {
        public int Size; public RECT Monitor; public RECT Work; public uint Flags;
        [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)] public string Device;
    }

    // One display: its GDI device name, such as \\.\DISPLAY1, its bounds and
    // its work area as [x, y, w, h] in physical pixels, and its effective DPI.
    public class Display {
        public string Device; public int[] Bounds; public int[] Work; public uint Dpi; public bool Primary;
    }

    static Display DisplayOf(IntPtr m) {
        var info = new MONITORINFOEX(); info.Size = Marshal.SizeOf(typeof(MONITORINFOEX));
        if (!GetMonitorInfoW(m, ref info)) throw new InvalidOperationException("GetMonitorInfo failed");
        uint dx, dy;
        if (GetDpiForMonitor(m, 0, out dx, out dy) != 0) dx = 0;
        var d = new Display();
        d.Device = info.Device;
        d.Bounds = new int[] { info.Monitor.L, info.Monitor.T, info.Monitor.R - info.Monitor.L, info.Monitor.B - info.Monitor.T };
        d.Work = new int[] { info.Work.L, info.Work.T, info.Work.R - info.Work.L, info.Work.B - info.Work.T };
        d.Dpi = dx;
        d.Primary = (info.Flags & 1) != 0;
        return d;
    }

    public static Display[] Monitors() {
        var list = new System.Collections.Generic.List<Display>();
        EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero, (IntPtr m, IntPtr hdc, ref RECT r, IntPtr l) => { list.Add(DisplayOf(m)); return true; }, IntPtr.Zero);
        return list.ToArray();
    }

    // The display h is on, or the nearest one.
    public static Display MonitorOf(IntPtr h) { return DisplayOf(MonitorFromWindow(h, 2)); }

    // The work area of the display h is on, as [x, y, w, h].
    public static int[] WorkArea(IntPtr h) { return MonitorOf(h).Work; }

    public static string Title(IntPtr h) { var s = new StringBuilder(256); GetWindowText(h, s, 256); return s.ToString(); }
    public static int ExStyle(IntPtr h) { return GetWindowLong(h, -20); }
    public static int Style(IntPtr h) { return GetWindowLong(h, -16); }
    public static uint Dpi(IntPtr h) { return GetDpiForWindow(h); }

    public static int[] ClientRect(IntPtr h) {
        RECT r; GetClientRect(h, out r);
        POINT p = new POINT(); ClientToScreen(h, ref p);
        return new int[] { p.X, p.Y, r.R - r.L, r.B - r.T };
    }

    public static int[] OuterRect(IntPtr h) {
        RECT r; GetWindowRect(h, out r);
        return new int[] { r.L, r.T, r.R - r.L, r.B - r.T };
    }

    public static string Describe(IntPtr h) {
        uint pid; GetWindowThreadProcessId(h, out pid);
        string name = "?";
        try { name = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch {}
        return name + "/" + pid + " [" + Title(h) + "]";
    }

    // The client area of h as PrintWindow renders it. Only h's own pixels,
    // never the screen.
    public static void Shot(IntPtr h, string path) {
        RECT w; GetWindowRect(h, out w);
        var c = ClientRect(h);
        using (var full = new Bitmap(w.R - w.L, w.B - w.T, PixelFormat.Format32bppArgb)) {
            using (var g = Graphics.FromImage(full)) {
                IntPtr hdc = g.GetHdc();
                bool ok = PrintWindow(h, hdc, PW_RENDERFULLCONTENT);
                g.ReleaseHdc(hdc);
                if (!ok) throw new InvalidOperationException("PrintWindow failed for " + Describe(h));
            }
            var crop = new Rectangle(c[0] - w.L, c[1] - w.T, c[2], c[3]);
            using (var client = full.Clone(crop, PixelFormat.Format32bppArgb)) {
                client.Save(path, ImageFormat.Png);
            }
        }
    }

    // Asks for the foreground without sending any input first. A key tap
    // would make the request succeed more often, but it would reach the
    // window someone else is using. When Windows refuses, Check throws and
    // nothing is sent.
    public static void Focus(IntPtr h) {
        if (!IsWindow(h)) throw new InvalidOperationException("not sent: the window is gone");
        if (GetForegroundWindow() == h) return;
        SetForegroundWindow(h);
        System.Threading.Thread.Sleep(50);
    }

    static void Own(IntPtr h) {
        Focus(h);
        Check(h);
    }

    static void Check(IntPtr h) {
        IntPtr fg = GetForegroundWindow();
        if (fg != h) throw new InvalidOperationException("not sent: the foreground window is " + Describe(fg) + ", not " + Describe(h));
    }

    static void CheckPoint(IntPtr h, int x, int y) {
        Check(h);
        POINT p = new POINT(); p.X = x; p.Y = y;
        IntPtr under = GetAncestor(WindowFromPoint(p), GA_ROOT);
        if (under != h) throw new InvalidOperationException("not sent: " + x + "," + y + " is over " + Describe(under) + ", not " + Describe(h));
    }

    static INPUT Key(ushort vk, ushort scan, uint flags) {
        var i = new INPUT(); i.type = 1; i.u.ki.vk = vk; i.u.ki.scan = scan; i.u.ki.flags = flags; return i;
    }

    static void Send(INPUT[] inputs) { SendInput((uint)inputs.Length, inputs, Marshal.SizeOf(typeof(INPUT))); }

    public static void Text(IntPtr h, string s) {
        Own(h);
        foreach (char ch in s) {
            Check(h);
            Send(new INPUT[] { Key(0, ch, 4), Key(0, ch, 4 | 2) });
            System.Threading.Thread.Sleep(4);
        }
    }

    public static void Typed(IntPtr h, string s, int gapMs) {
        Own(h);
        foreach (char ch in s) {
            Check(h);
            short r = VkKeyScanW(ch);
            if (r == -1) {
                Send(new INPUT[] { Key(0, ch, 4), Key(0, ch, 4 | 2) });
            } else {
                ushort[] mods = (r & 0x100) != 0 ? new ushort[] { 0x10 } : new ushort[0];
                Send(Chord(mods, (ushort)(r & 0xff)));
            }
            System.Threading.Thread.Sleep(gapMs);
        }
    }

    static INPUT[] Chord(ushort[] mods, ushort vk) {
        var list = new System.Collections.Generic.List<INPUT>();
        foreach (var m in mods) list.Add(Key(m, 0, 0));
        // The arrows, Home, End, PageUp, PageDown, Insert, and Delete are
        // extended keys. Sent without the flag they are the number pad's,
        // and with Num Lock on Windows drops Shift from them.
        uint ext = (vk >= 0x21 && vk <= 0x28) || vk == 0x2D || vk == 0x2E ? 1u : 0u;
        list.Add(Key(vk, 0, ext));
        list.Add(Key(vk, 0, ext | 2));
        for (int i = mods.Length - 1; i >= 0; i--) list.Add(Key(mods[i], 0, 2));
        return list.ToArray();
    }

    public static void Vk(IntPtr h, ushort[] mods, ushort vk) {
        Own(h);
        Send(Chord(mods, vk));
    }

    static void Mouse(uint flags) {
        var i = new INPUT(); i.type = 0; i.u.mi.flags = flags;
        Send(new INPUT[] { i });
    }

    // Client coordinates. Checks the foreground and the window under the
    // point before the button goes down.
    public static void Click(IntPtr h, int x, int y) {
        Own(h);
        var c = ClientRect(h);
        SetCursorPos(c[0] + x, c[1] + y);
        System.Threading.Thread.Sleep(30);
        CheckPoint(h, c[0] + x, c[1] + y);
        Mouse(0x0002);
        System.Threading.Thread.Sleep(30);
        Mouse(0x0004);
    }

    // Turns the wheel over a client point. Positive notches scroll down.
    public static void Wheel(IntPtr h, int x, int y, int notches) {
        Own(h);
        var c = ClientRect(h);
        SetCursorPos(c[0] + x, c[1] + y);
        System.Threading.Thread.Sleep(30);
        CheckPoint(h, c[0] + x, c[1] + y);
        var i = new INPUT(); i.type = 0; i.u.mi.flags = 0x0800;
        i.u.mi.data = unchecked((uint)(-120 * notches));
        Send(new INPUT[] { i });
    }

    [DllImport("winmm.dll")] static extern uint timeBeginPeriod(uint ms);
    [DllImport("winmm.dll")] static extern uint timeEndPeriod(uint ms);

    // Turns the wheel one notch at a time, gapMs apart, over a client
    // point, with Ctrl held throughout when ctrl. Positive notches scroll
    // down. The foreground and the window under the point are checked
    // before every notch, and the system timer runs at 1 ms meanwhile, so
    // the gaps hold. Ctrl goes up again even when a check throws.
    public static void WheelRun(IntPtr h, int x, int y, int notches, int gapMs, bool ctrl) {
        Own(h);
        var c = ClientRect(h);
        SetCursorPos(c[0] + x, c[1] + y);
        System.Threading.Thread.Sleep(30);
        timeBeginPeriod(1);
        if (ctrl) Send(new INPUT[] { Key(0x11, 0, 0) });
        try {
            var sw = System.Diagnostics.Stopwatch.StartNew();
            for (int k = 0; k < Math.Abs(notches); k++) {
                CheckPoint(h, c[0] + x, c[1] + y);
                var i = new INPUT(); i.type = 0; i.u.mi.flags = 0x0800;
                i.u.mi.data = unchecked((uint)(notches > 0 ? -120 : 120));
                Send(new INPUT[] { i });
                while (sw.ElapsedMilliseconds < (long)(k + 1) * gapMs) System.Threading.Thread.Sleep(1);
            }
        } finally {
            if (ctrl) Send(new INPUT[] { Key(0x11, 0, 2) });
            timeEndPeriod(1);
        }
    }

    // Turns the wheel through runs of notches, one notch every gapMs with
    // no pause between runs, so a frame interval measured over the sweep
    // never spans a pause. Each run's sign is its direction, positive down.
    public static void WheelSweep(IntPtr h, int x, int y, int[] runs, int gapMs, bool ctrl) {
        Own(h);
        var c = ClientRect(h);
        SetCursorPos(c[0] + x, c[1] + y);
        System.Threading.Thread.Sleep(30);
        timeBeginPeriod(1);
        if (ctrl) Send(new INPUT[] { Key(0x11, 0, 0) });
        try {
            var sw = System.Diagnostics.Stopwatch.StartNew();
            long k = 0;
            foreach (int run in runs) {
                for (int n = 0; n < Math.Abs(run); n++) {
                    CheckPoint(h, c[0] + x, c[1] + y);
                    var i = new INPUT(); i.type = 0; i.u.mi.flags = 0x0800;
                    i.u.mi.data = unchecked((uint)(run > 0 ? -120 : 120));
                    Send(new INPUT[] { i });
                    k++;
                    while (sw.ElapsedMilliseconds < k * gapMs) System.Threading.Thread.Sleep(1);
                }
            }
        } finally {
            if (ctrl) Send(new INPUT[] { Key(0x11, 0, 2) });
            timeEndPeriod(1);
        }
    }

    // Sets the outer size of h, which must belong to process pid, without
    // moving or activating it.
    public static void Resize(IntPtr h, uint pid, int width, int height) {
        if (!IsWindow(h)) throw new InvalidOperationException("not resized: the window is gone");
        uint owner; GetWindowThreadProcessId(h, out owner);
        if (owner != pid) throw new InvalidOperationException("not resized: " + Describe(h) + " is not process " + pid);
        const uint SWP_NOMOVE = 0x2, SWP_NOZORDER = 0x4, SWP_NOACTIVATE = 0x10;
        if (!SetWindowPos(h, IntPtr.Zero, 0, 0, width, height, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE))
            throw new InvalidOperationException("SetWindowPos failed for " + Describe(h));
    }

    // Presses at the first point, moves through the rest, and releases. If
    // h loses the foreground midway it releases the button and throws, so
    // the button is never left down.
    public static void Drag(IntPtr h, int[] points, int stepMs) {
        Own(h);
        var c = ClientRect(h);
        SetCursorPos(c[0] + points[0], c[1] + points[1]);
        System.Threading.Thread.Sleep(20);
        CheckPoint(h, c[0] + points[0], c[1] + points[1]);
        Mouse(0x0002);
        try {
            for (int i = 2; i < points.Length; i += 2) {
                Check(h);
                SetCursorPos(c[0] + points[i], c[1] + points[i + 1]);
                System.Threading.Thread.Sleep(stepMs);
            }
        } finally {
            Mouse(0x0004);
        }
    }
}
'@
}

$script:VkNames = @{
    'Ctrl' = 0x11; 'Shift' = 0x10; 'Alt' = 0x12; 'Win' = 0x5B
    'Enter' = 0x0D; 'Esc' = 0x1B; 'Tab' = 0x09; 'Backspace' = 0x08; 'Delete' = 0x2E; 'Space' = 0x20
    'Left' = 0x25; 'Up' = 0x26; 'Right' = 0x27; 'Down' = 0x28; 'Home' = 0x24; 'End' = 0x23
    'PageUp' = 0x21; 'PageDown' = 0x22; 'Backtick' = 0xC0
    'F1' = 0x70; 'F2' = 0x71; 'F3' = 0x72; 'F4' = 0x73; 'F5' = 0x74; 'F6' = 0x75
    'F7' = 0x76; 'F8' = 0x77; 'F9' = 0x78; 'F10' = 0x79; 'F11' = 0x7A; 'F12' = 0x7B
}

# -Tool waits for a tool window, such as the floating icon, instead.
function Wait-Window {
    param([int]$ProcessId, [int]$TimeoutMs = 15000, [string]$Title, [switch]$Tool)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        $hs = if ($Tool) { [FlumenWin]::ToolWindowsOf([uint32]$ProcessId) } else { [FlumenWin]::WindowsOf([uint32]$ProcessId) }
        if ($Title) { $hs = $hs | Where-Object { [FlumenWin]::Title($_) -like $Title } }
        if ($hs) { return @($hs)[0] }
        Start-Sleep -Milliseconds 50
    }
    throw "no window for process $ProcessId"
}

function Save-WindowShot { param($Hwnd, [string]$Path) [FlumenWin]::Shot($Hwnd, $Path) }

function Send-Text { param($Hwnd, [string]$Text) [FlumenWin]::Text($Hwnd, $Text) }

function Send-Typed { param($Hwnd, [string]$Text, [int]$GapMs = 6) [FlumenWin]::Typed($Hwnd, $Text, $GapMs) }

function Get-Foreground { [FlumenWin]::Describe([FlumenWin]::GetForegroundWindow()) }

function Send-Key {
    param($Hwnd, [string]$Combo)
    $parts = $Combo -split '\+'
    $mods = @($parts[0..($parts.Count - 2)] | Where-Object { $_ } | ForEach-Object { [uint16]$script:VkNames[$_] })
    $last = $parts[-1]
    $vk = if ($script:VkNames.ContainsKey($last)) { $script:VkNames[$last] } elseif ($last.Length -eq 1) { [int][char]$last.ToUpper() } else { throw "unknown key $last" }
    if ($parts.Count -eq 1) { $mods = [uint16[]]@() }
    [FlumenWin]::Vk($Hwnd, [uint16[]]$mods, [uint16]$vk)
}

function Click-Client { param($Hwnd, [int]$X, [int]$Y) [FlumenWin]::Click($Hwnd, $X, $Y) }

function Drag-Client { param($Hwnd, [int[]]$Points, [int]$StepMs = 8) [FlumenWin]::Drag($Hwnd, $Points, $StepMs) }

function Send-Wheel { param($Hwnd, [int]$X, [int]$Y, [int]$Notches) [FlumenWin]::Wheel($Hwnd, $X, $Y, $Notches) }

function Send-WheelRun { param($Hwnd, [int]$X, [int]$Y, [int]$Notches, [int]$GapMs = 4, [switch]$Ctrl) [FlumenWin]::WheelRun($Hwnd, $X, $Y, $Notches, $GapMs, [bool]$Ctrl) }

function Send-WheelSweep { param($Hwnd, [int]$X, [int]$Y, [int[]]$Runs, [int]$GapMs = 4, [switch]$Ctrl) [FlumenWin]::WheelSweep($Hwnd, $X, $Y, $Runs, $GapMs, [bool]$Ctrl) }

function Resize-Window { param($Hwnd, [int]$ProcessId, [int]$Width, [int]$Height) [FlumenWin]::Resize($Hwnd, [uint32]$ProcessId, $Width, $Height) }
