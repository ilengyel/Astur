param([ValidateRange(1, 86400)][int]$Seconds = 25)
$ErrorActionPreference = 'Stop'
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class BandWatch {
    [StructLayout(LayoutKind.Sequential)] struct Rect { public int Left, Top, Right, Bottom; }
    [StructLayout(LayoutKind.Sequential)] struct Point { public int X, Y; }
    delegate bool EnumProc(IntPtr h, IntPtr data);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr data);
    [DllImport("user32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int max);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Rect r);
    [DllImport("user32.dll")] static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint flags);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Point p);
    [DllImport("user32.dll")] static extern bool GetWindowBand(IntPtr h, out uint band);
    [DllImport("user32.dll")] static extern IntPtr SetThreadDpiAwarenessContext(IntPtr context);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern IntPtr FindWindow(string cls, string name);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);

    static string Class(IntPtr h) { var s = new StringBuilder(128); GetClassNameW(h, s, s.Capacity); return s.ToString(); }

    public static void Run(int seconds) {
        SetThreadDpiAwarenessContext(new IntPtr(-4));
        IntPtr shell = FindWindow("Shell_TrayWnd", null);
        if (shell == IntPtr.Zero) throw new InvalidOperationException("Could not find Shell_TrayWnd.");
        var strips = new List<IntPtr>(); var shells = new List<IntPtr> { shell };
        EnumWindows((h, d) => { string c = Class(h); if (c == "astur_taskbar" && IsWindowVisible(h)) strips.Add(h); if (c == "Shell_SecondaryTrayWnd") shells.Add(h); return true; }, IntPtr.Zero);
        Console.WriteLine("shells={0} strips={1}", shells.Count, strips.Count);
        var watch = Stopwatch.StartNew();
        string prev = null;
        while (watch.ElapsedMilliseconds < seconds * 1000) {
            var z = new List<IntPtr>();
            EnumWindows((h, d) => { z.Add(h); return true; }, IntPtr.Zero);
            IntPtr fg = GetForegroundWindow();
            uint fb; GetWindowBand(fg, out fb);
            uint fpid; GetWindowThreadProcessId(fg, out fpid);
            string pname = "?"; try { pname = Process.GetProcessById((int)fpid).ProcessName; } catch {}
            var sbuf = new StringBuilder();
            sbuf.AppendFormat("fg={0}/{1}(band {2})", pname, Class(fg), fb);
            foreach (var sh in shells) { uint b; GetWindowBand(sh, out b); sbuf.AppendFormat(" {0}(z={1},band={2})", Class(sh) == "Shell_TrayWnd" ? "tray" : "tray2", z.IndexOf(sh), b); }
            foreach (var st in strips) {
                Rect r; GetWindowRect(st, out r);
                var pt = new Point { X = (r.Left + r.Right) / 2, Y = (r.Top + r.Bottom) / 2 };
                IntPtr hit = GetAncestor(WindowFromPoint(pt), 2);
                uint b; GetWindowBand(st, out b);
                sbuf.AppendFormat(" strip@{0},{1}(z={2},band={3},vis={4},hit={5})", r.Left, r.Top, z.IndexOf(st), b, IsWindowVisible(st), hit == st ? "self" : Class(hit));
            }
            string line = sbuf.ToString();
            if (line != prev) { prev = line; Console.WriteLine("+{0,5}ms {1}", watch.ElapsedMilliseconds, line); }
            Thread.Sleep(10);
        }
    }
}
'@
[BandWatch]::Run($Seconds)
