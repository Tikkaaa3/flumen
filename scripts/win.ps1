# Dot-source this file to drive and capture native windows from PowerShell.
#   . .\scripts\win.ps1
#   $h = Wait-Window -ProcessId $p.Id
#   Save-WindowShot $h out\shot.png
#   Send-Text "hello"; Send-Key 'Ctrl+A'; Click-Client $h 100 200

Add-Type -AssemblyName System.Drawing.Common, System.Drawing.Primitives
if (-not ('FocusWin' -as [type])) {
Add-Type -ReferencedAssemblies System.Drawing.Common, System.Drawing.Primitives, System.Collections, System.Threading.Thread, System.Runtime.InteropServices, System.Linq, System.Private.Windows.GdiPlus, System.Private.Windows.Core, System.ComponentModel.Primitives, System.Diagnostics.Process -TypeDefinition @'
using System;
using System.Drawing;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;
using System.Text;

public static class FocusWin {
    [DllImport("user32.dll")] static extern bool SetProcessDpiAwarenessContext(IntPtr v);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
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
    [DllImport("user32.dll")] static extern void keybd_event(byte vk, byte scan, uint flags, UIntPtr extra);
    delegate bool EnumProc(IntPtr h, IntPtr l);

    [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] struct MOUSEINPUT { public int dx, dy; public uint data, flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Sequential)] struct KEYBDINPUT { public ushort vk, scan; public uint flags, time; public IntPtr extra; }
    [StructLayout(LayoutKind.Explicit)] struct UNION { [FieldOffset(0)] public MOUSEINPUT mi; [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)] struct INPUT { public uint type; public UNION u; }

    static FocusWin() { SetProcessDpiAwarenessContext(new IntPtr(-4)); }

    public static IntPtr[] WindowsOf(uint pid) {
        var list = new System.Collections.Generic.List<IntPtr>();
        EnumWindows((h, l) => {
            uint p; GetWindowThreadProcessId(h, out p);
            RECT r; GetWindowRect(h, out r);
            if (p == pid && IsWindowVisible(h) && r.R - r.L > 0 && r.B - r.T > 0) list.Add(h);
            return true;
        }, IntPtr.Zero);
        return list.ToArray();
    }

    public static string Title(IntPtr h) { var s = new StringBuilder(256); GetWindowText(h, s, 256); return s.ToString(); }
    public static int ExStyle(IntPtr h) { return GetWindowLong(h, -20); }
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

    public static void Shot(IntPtr h, string path) {
        var c = ClientRect(h);
        using (var bmp = new Bitmap(c[2], c[3]))
        using (var g = Graphics.FromImage(bmp)) {
            g.CopyFromScreen(c[0], c[1], 0, 0, new Size(c[2], c[3]));
            bmp.Save(path, ImageFormat.Png);
        }
    }

    public static void ShotScreen(int x, int y, int w, int hgt, string path) {
        using (var bmp = new Bitmap(w, hgt))
        using (var g = Graphics.FromImage(bmp)) {
            g.CopyFromScreen(x, y, 0, 0, new Size(w, hgt));
            bmp.Save(path, ImageFormat.Png);
        }
    }

    static INPUT Key(ushort vk, ushort scan, uint flags) {
        var i = new INPUT(); i.type = 1; i.u.ki.vk = vk; i.u.ki.scan = scan; i.u.ki.flags = flags; return i;
    }

    public static void Text(string s) {
        foreach (char ch in s) {
            var arr = new INPUT[] { Key(0, ch, 4), Key(0, ch, 4 | 2) };
            SendInput(2, arr, Marshal.SizeOf(typeof(INPUT)));
            System.Threading.Thread.Sleep(4);
        }
    }

    [DllImport("user32.dll")] static extern short VkKeyScanW(char ch);

    public static void Typed(string s) {
        foreach (char ch in s) {
            short r = VkKeyScanW(ch);
            if (r == -1) { Text(ch.ToString()); continue; }
            ushort vk = (ushort)(r & 0xff);
            ushort[] mods = (r & 0x100) != 0 ? new ushort[] { 0x10 } : new ushort[0];
            Vk(mods, vk);
            System.Threading.Thread.Sleep(6);
        }
    }

    public static string Describe(IntPtr h) {
        uint pid; GetWindowThreadProcessId(h, out pid);
        string name = "?";
        try { name = System.Diagnostics.Process.GetProcessById((int)pid).ProcessName; } catch {}
        return name + "/" + pid + " [" + Title(h) + "]";
    }

    public static void Vk(ushort[] mods, ushort vk) {
        var list = new System.Collections.Generic.List<INPUT>();
        foreach (var m in mods) list.Add(Key(m, 0, 0));
        list.Add(Key(vk, 0, 0));
        list.Add(Key(vk, 0, 2));
        for (int i = mods.Length - 1; i >= 0; i--) list.Add(Key(mods[i], 0, 2));
        SendInput((uint)list.Count, list.ToArray(), Marshal.SizeOf(typeof(INPUT)));
    }

    static void Mouse(uint flags) {
        var i = new INPUT(); i.type = 0; i.u.mi.flags = flags;
        SendInput(1, new INPUT[] { i }, Marshal.SizeOf(typeof(INPUT)));
    }

    public static void MoveTo(int x, int y) { SetCursorPos(x, y); }
    public static void Down() { Mouse(0x0002); }
    public static void Up() { Mouse(0x0004); }

    public static void Focus(IntPtr h) {
        keybd_event(0x12, 0, 0, UIntPtr.Zero);
        keybd_event(0x12, 0, 2, UIntPtr.Zero);
        SetForegroundWindow(h);
    }
}
'@
}

$script:VkNames = @{
    'Ctrl' = 0x11; 'Shift' = 0x10; 'Alt' = 0x12; 'Win' = 0x5B
    'Enter' = 0x0D; 'Esc' = 0x1B; 'Tab' = 0x09; 'Backspace' = 0x08; 'Delete' = 0x2E; 'Space' = 0x20
    'Left' = 0x25; 'Up' = 0x26; 'Right' = 0x27; 'Down' = 0x28; 'Home' = 0x24; 'End' = 0x23
    'PageUp' = 0x21; 'PageDown' = 0x22
    'F1' = 0x70; 'F2' = 0x71; 'F3' = 0x72; 'F4' = 0x73; 'F5' = 0x74; 'F6' = 0x75
    'F7' = 0x76; 'F8' = 0x77; 'F9' = 0x78; 'F10' = 0x79; 'F11' = 0x7A; 'F12' = 0x7B
}

function Wait-Window {
    param([int]$ProcessId, [int]$TimeoutMs = 15000, [string]$Title)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($sw.ElapsedMilliseconds -lt $TimeoutMs) {
        $hs = [FocusWin]::WindowsOf([uint32]$ProcessId)
        if ($Title) { $hs = $hs | Where-Object { [FocusWin]::Title($_) -like $Title } }
        if ($hs) { return @($hs)[0] }
        Start-Sleep -Milliseconds 50
    }
    throw "no window for process $ProcessId"
}

function Save-WindowShot { param($Hwnd, [string]$Path) [FocusWin]::Shot($Hwnd, $Path) }

function Send-Text { param([string]$Text) [FocusWin]::Text($Text) }

function Send-Typed { param([string]$Text) [FocusWin]::Typed($Text) }

function Get-Foreground { [FocusWin]::Describe([FocusWin]::GetForegroundWindow()) }

function Send-Key {
    param([string]$Combo)
    $parts = $Combo -split '\+'
    $mods = @($parts[0..($parts.Count - 2)] | Where-Object { $_ } | ForEach-Object { [uint16]$script:VkNames[$_] })
    $last = $parts[-1]
    $vk = if ($script:VkNames.ContainsKey($last)) { $script:VkNames[$last] } elseif ($last.Length -eq 1) { [int][char]$last.ToUpper() } else { throw "unknown key $last" }
    if ($parts.Count -eq 1) { $mods = [uint16[]]@() }
    [FocusWin]::Vk([uint16[]]$mods, [uint16]$vk)
}

function Click-Client {
    param($Hwnd, [int]$X, [int]$Y)
    $c = [FocusWin]::ClientRect($Hwnd)
    [FocusWin]::MoveTo($c[0] + $X, $c[1] + $Y); Start-Sleep -Milliseconds 30
    [FocusWin]::Down(); Start-Sleep -Milliseconds 30; [FocusWin]::Up()
}

function Drag-Client {
    param($Hwnd, [int[]]$Points, [int]$StepMs = 8)
    $c = [FocusWin]::ClientRect($Hwnd)
    [FocusWin]::MoveTo($c[0] + $Points[0], $c[1] + $Points[1]); Start-Sleep -Milliseconds 20
    [FocusWin]::Down()
    for ($i = 2; $i -lt $Points.Count; $i += 2) {
        [FocusWin]::MoveTo($c[0] + $Points[$i], $c[1] + $Points[$i + 1]); Start-Sleep -Milliseconds $StepMs
    }
    [FocusWin]::Up()
}
