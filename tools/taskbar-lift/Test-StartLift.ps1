# Drives Start open/close scenarios and logs Explorer's taskbar band.
# See README.md. Takes over mouse and keyboard while running, except -LocateOnly.
#
#   .\Test-StartLift.ps1 -AppPoint 400,400                  # all scenarios, Astur as-is
#   .\Test-StartLift.ps1 -AppPoint 400,400 -QuitAstur       # control, restarts Astur
param(
    [ValidateSet('StartButton', 'EmptyTaskbar', 'AppButton', 'Esc')]
    [string[]]$Scenarios = @('StartButton', 'EmptyTaskbar', 'AppButton', 'Esc'),
    [int]$SampleMs = 6000,
    # Physical (PMv2) point inside an ordinary app window on the primary monitor.
    [int[]]$AppPoint,
    [switch]$QuitAstur,
    # Print the located click targets and current state, then exit (no input sent).
    [switch]$LocateOnly,
    [string]$AsturExe = (Join-Path $PSScriptRoot '..\..\target\x86_64-pc-windows-gnu\release\astur.exe'),
    [string]$OutDir = (Join-Path $env:TEMP 'astur-start-lift')
)
$ErrorActionPreference = 'Stop'
if (-not $LocateOnly -and $AppPoint.Count -ne 2) {
    throw 'Driven runs need -AppPoint x,y inside an ordinary app window. The probe clicks that point to reset the taskbar.'
}
if ($QuitAstur) { $AsturExe = (Resolve-Path -LiteralPath $AsturExe).Path }
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes, System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

public static class Lift {
    [StructLayout(LayoutKind.Sequential)] public struct Pt { public int X, Y; }
    [StructLayout(LayoutKind.Sequential)] public struct Rc { public int L, T, R, B; }
    [StructLayout(LayoutKind.Sequential)] struct LastInput { public uint Size, Tick; }
    delegate bool EnumProc(IntPtr h, IntPtr d);
    [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc cb, IntPtr d);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string n);
    [DllImport("user32.dll")] public static extern bool GetWindowBand(IntPtr h, out uint b);
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
    [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, IntPtr pid);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    [DllImport("user32.dll")] static extern bool AttachThreadInput(uint a, uint b, bool f);
    [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassNameW(IntPtr h, StringBuilder s, int m);
    [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
    [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
    [DllImport("user32.dll")] public static extern bool GetCursorPos(out Pt p);
    [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, uint d, UIntPtr e);
    [DllImport("user32.dll")] static extern void keybd_event(byte k, byte s, uint f, UIntPtr e);
    [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
    [DllImport("user32.dll")] static extern bool GetWindowRect(IntPtr h, out Rc r);
    [DllImport("user32.dll")] static extern IntPtr WindowFromPoint(Pt p);
    [DllImport("user32.dll")] static extern IntPtr GetAncestor(IntPtr h, uint f);
    [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LastInput li);
    [DllImport("user32.dll")] static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);

    public static Stopwatch Sw = Stopwatch.StartNew();
    public static List<string> Log = new List<string>();
    public static IntPtr Tray;
    static string prev;
    static uint expectedInput;

    public static string Class(IntPtr h) { var s = new StringBuilder(128); GetClassNameW(h, s, 128); return s.ToString(); }
    static string Proc(IntPtr h) {
        uint pid; GetWindowThreadProcessId(h, out pid);
        try { return Process.GetProcessById((int)pid).ProcessName; } catch { return "?"; }
    }
    public static string Fg() { IntPtr f = GetForegroundWindow(); return Proc(f) + "/" + Class(f); }
    public static bool StartOpen() { string f = Fg(); return f.StartsWith("SearchHost/") || f.StartsWith("StartMenuExperienceHost/"); }
    public static uint Band(IntPtr h) { uint b; GetWindowBand(h, out b); return b; }

    // FindWindowEx loops missed these windows in PowerShell probes; EnumWindows is reliable.
    public static List<IntPtr> TopLevel(string cls, uint pidFilter) {
        var r = new List<IntPtr>();
        EnumWindows((h, d) => {
            if (Class(h) == cls) { uint p; GetWindowThreadProcessId(h, out p); if (pidFilter == 0 || p == pidFilter) r.Add(h); }
            return true;
        }, IntPtr.Zero);
        return r;
    }
    public static bool Enumerated(IntPtr target) {
        bool found = false;
        EnumWindows((h, d) => { if (h == target) { found = true; return false; } return true; }, IntPtr.Zero);
        return found;
    }

    public static string State() {
        var sb = new StringBuilder();
        sb.AppendFormat("fg={0} tray band={1} enum={2}", Fg(), Band(Tray), Enumerated(Tray) ? 1 : 0);
        foreach (var s in TopLevel("astur_taskbar", 0)) {
            Rc r; GetWindowRect(s, out r);
            var pt = new Pt { X = (r.L + r.R) / 2, Y = (r.T + r.B) / 2 };
            IntPtr hit = GetAncestor(WindowFromPoint(pt), 2);
            sb.AppendFormat(" strip@{0},{1}(vis={2},hit={3})", r.L, r.T, IsWindowVisible(s) ? 1 : 0, hit == s ? "self" : Class(hit));
        }
        return sb.ToString();
    }
    public static void Write(string line) { line = string.Format("{0,6}ms {1}", Sw.ElapsedMilliseconds, line); Log.Add(line); Console.WriteLine(line); }
    public static void Note(string what) { Write("** " + what); prev = null; }

    static uint InputTick() { var li = new LastInput { Size = 8 }; GetLastInputInfo(ref li); return li.Tick; }
    static void Injected() { Thread.Sleep(5); expectedInput = InputTick(); }
    public static void ArmInputWatch() { expectedInput = InputTick(); }

    // Logs state changes; flags input this script did not inject (someone touched the machine).
    public static void Sample(int ms) {
        long end = Sw.ElapsedMilliseconds + ms;
        while (Sw.ElapsedMilliseconds < end) {
            uint tick = InputTick();
            if (tick != expectedInput) { expectedInput = tick; Note("USER INPUT detected: results after this are suspect"); }
            string s = State();
            if (s != prev) { prev = s; Write(s); }
            Thread.Sleep(15);
        }
    }
    public static void Move(int x, int y) { SetCursorPos(x, y); Injected(); }
    public static void Click(int x, int y) {
        SetCursorPos(x, y); Thread.Sleep(60);
        mouse_event(2, 0, 0, 0, UIntPtr.Zero); Thread.Sleep(40); mouse_event(4, 0, 0, 0, UIntPtr.Zero);
        Injected();
    }
    public static void Key(byte vk) { keybd_event(vk, 0, 0, UIntPtr.Zero); keybd_event(vk, 0, 2, UIntPtr.Zero); Injected(); }

    // Reset measured 2026-12-01: make the taskbar the real foreground, then a real
    // click on an app deactivates it and Explorer drops band 6 within 20 ms. A click
    // on an app that is already foreground does NOT drop the band.
    public static bool ResetLift(int appX, int appY) {
        if (Band(Tray) == 1) return true;
        uint me = GetCurrentThreadId(), t = GetWindowThreadProcessId(GetForegroundWindow(), IntPtr.Zero);
        bool a = AttachThreadInput(me, t, true); SetForegroundWindow(Tray); if (a) AttachThreadInput(me, t, false);
        Thread.Sleep(100); Click(appX, appY); Thread.Sleep(300);
        return Band(Tray) == 1;
    }

    public static Rc RectOf(IntPtr h) { Rc r; GetWindowRect(h, out r); return r; }
    public static bool CloseMarker(uint pid) {
        foreach (var h in TopLevel("astur_marker", pid)) { PostMessage(h, 0x10, IntPtr.Zero, IntPtr.Zero); return true; }
        return false;
    }
}
'@
[void][Lift]::SetThreadDpiAwarenessContext([IntPtr](-4))
[Lift]::Tray = [Lift]::FindWindow('Shell_TrayWnd', $null)

function Save-Shot($r, $path) {
    $w = $r.R - $r.L; $h = $r.B - $r.T
    if ($w -le 0 -or $h -le 0) { return }
    $bmp = New-Object System.Drawing.Bitmap $w, $h
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    try { $g.CopyFromScreen($r.L, $r.T, 0, 0, (New-Object System.Drawing.Size $w, $h)); $bmp.Save($path) } finally { $g.Dispose(); $bmp.Dispose() }
}

function Find-Taskbar {
    # Windows can move the buttons between runs.
    $root = [System.Windows.Automation.AutomationElement]::FromHandle([Lift]::Tray)
    $all = @($root.FindAll('Descendants', [System.Windows.Automation.Condition]::TrueCondition))
    $tb = $root.Current.BoundingRectangle
    $vertical = $tb.Height -gt $tb.Width
    $start = ($all | Where-Object { $_.Current.AutomationId -eq 'StartButton' } | Select-Object -First 1).Current.BoundingRectangle
    $app = ($all | Where-Object { $_.Current.AutomationId -like 'Appid:*' -and $_.Current.Name -match 'running window' } |
        Select-Object -Last 1).Current.BoundingRectangle
    $spans = @($all | Where-Object { $_.Current.ControlType -eq [System.Windows.Automation.ControlType]::Button } | ForEach-Object {
            $r = $_.Current.BoundingRectangle
            if ($vertical) { [pscustomobject]@{ A = $r.Top; B = $r.Bottom } } else { [pscustomobject]@{ A = $r.Left; B = $r.Right } }
        } | Sort-Object A)
    # Astur's strip overlays the taskbar; a click there is not an empty-taskbar click.
    $spans = @($spans) + @([Lift]::TopLevel('astur_taskbar', 0) | ForEach-Object {
            $r = [Lift]::RectOf($_)
            if ($r.L -lt $tb.Right -and $r.R -gt $tb.Left -and $r.T -lt $tb.Bottom -and $r.B -gt $tb.Top) {
                if ($vertical) { [pscustomobject]@{ A = $r.T; B = $r.B } } else { [pscustomobject]@{ A = $r.L; B = $r.R } }
            }
        }) | Sort-Object A
    # Largest gap between buttons along the taskbar's axis is the empty spot.
    $edge = if ($vertical) { $tb.Top } else { $tb.Left }
    $best = 0; $empty = $edge
    foreach ($s in $spans) {
        if ($s.A - $edge -gt $best) { $best = $s.A - $edge; $empty = $edge + $best / 2 }
        $edge = [Math]::Max($edge, $s.B)
    }
    $mid = {
        param($r)
        if ($r -and -not $r.IsEmpty -and $r.Width -gt 0 -and $r.Height -gt 0) {
            , @([int]($r.X + $r.Width / 2), [int]($r.Y + $r.Height / 2))
        }
    }
    $byName = { param($re) ($all | Where-Object { $_.Current.Name -match $re } | Select-Object -First 1).Current.BoundingRectangle }
    $cross = if ($vertical) { [int]($tb.X + $tb.Width / 2) } else { [int]($tb.Y + $tb.Height / 2) }
    [pscustomobject]@{
        Start = & $mid $start
        App = & $mid $app
        Empty = if ($best -gt 0) {
            if ($vertical) { @($cross, [int]$empty) } else { @([int]$empty, $cross) }
        }
        EmptyGap = [int]$best
        # An app button grouping 2+ windows: a click opens thumbnail previews.
        Group = & $mid (& $byName '\b(?:[2-9]|\d{2,}) running windows')
        Overflow = & $mid (& $byName '^Show Hidden Icons')
        Clock = & $mid (& $byName '^Clock')
    }
}

if ($LocateOnly) {
    $targets = Find-Taskbar
    $targets | Format-List | Out-String | Write-Host
    Write-Host ([Lift]::State())
    return $targets
}

New-Item -ItemType Directory -Force $OutDir | Out-Null
$noticeFile = Join-Path $OutDir "astur-start-notice-$PID.ps1"
Set-Content -LiteralPath $noticeFile -Value @'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -ReferencedAssemblies System.Windows.Forms,System.Drawing -TypeDefinition @"
using System.Windows.Forms;
public class Notice : Form {
    protected override bool ShowWithoutActivation { get { return true; } }
    // WS_EX_NOACTIVATE | TOPMOST | TOOLWINDOW | TRANSPARENT: never takes focus or clicks.
    protected override CreateParams CreateParams { get { var p = base.CreateParams; p.ExStyle |= 0x08000000 | 0x8 | 0x80 | 0x20; return p; } }
}
"@
$f = New-Object Notice
$f.FormBorderStyle = 'None'; $f.BackColor = [System.Drawing.Color]::FromArgb(40,40,40); $f.ForeColor = 'White'
$s = [System.Windows.Forms.Screen]::AllScreens | Sort-Object { $_.Primary } | Select-Object -First 1
$f.StartPosition = 'Manual'; $f.TopMost = $true
$f.Bounds = New-Object System.Drawing.Rectangle ($s.Bounds.X + 100), ($s.Bounds.Y + 100), 900, 200
$l = New-Object System.Windows.Forms.Label; $l.Dock = 'Fill'; $l.TextAlign = 'MiddleCenter'
$l.Font = New-Object System.Drawing.Font('Segoe UI', 18)
$l.Text = "Start-menu test running.`nPlease don't touch the mouse or keyboard."
$f.Controls.Add($l)
[System.Windows.Forms.Application]::Run($f)
'@

$astur = Get-Process astur -ErrorAction SilentlyContinue | Select-Object -First 1
$saved = New-Object Lift+Pt; [void][Lift]::GetCursorPos([ref]$saved)
$notice = Start-Process powershell -ArgumentList '-NoProfile', '-STA', '-WindowStyle', 'Hidden', '-File', "`"$noticeFile`"" -PassThru
Start-Sleep -Milliseconds 1500
$results = @()
try {
    if ($QuitAstur -and $astur) {
        [void][Lift]::CloseMarker([uint32]$astur.Id)
        [Lift]::Note("quit Astur pid $($astur.Id): exited=$($astur.WaitForExit(8000))")
    }
    [Lift]::Note("astur running=$([bool](Get-Process astur -ErrorAction SilentlyContinue))")
    foreach ($scenario in $Scenarios) {
        [Lift]::Move($AppPoint[0], $AppPoint[1])
        if (-not [Lift]::ResetLift($AppPoint[0], $AppPoint[1])) { [Lift]::Note('WARNING: could not reset lift; skipping'); continue }
        $tb = Find-Taskbar
        if (-not $tb.Start -or ($scenario -eq 'AppButton' -and -not $tb.App) -or ($scenario -eq 'EmptyTaskbar' -and -not $tb.Empty)) {
            [Lift]::Note("WARNING: could not locate targets for $scenario; skipping")
            continue
        }
        [Lift]::Note("=== $scenario start=$($tb.Start -join ',') app=$($tb.App -join ',') empty=$($tb.Empty -join ',') (gap $($tb.EmptyGap)px)")
        [Lift]::ArmInputWatch(); [Lift]::Sample(800)
        [Lift]::Note('open Start'); [Lift]::Click($tb.Start[0], $tb.Start[1]); [Lift]::Sample(1500)
        if (-not [Lift]::StartOpen()) {
            # XamlExplorerHostIslandWindow here means an app button's preview opened: wrong target.
            [Lift]::Note("WARNING: Start not foreground (fg=$([Lift]::Fg())); skipping"); [Lift]::Key(0x1B); continue
        }
        [Lift]::Note("close via $scenario")
        switch ($scenario) {
            'StartButton' { [Lift]::Click($tb.Start[0], $tb.Start[1]) }
            'EmptyTaskbar' { [Lift]::Click($tb.Empty[0], $tb.Empty[1]) }
            'AppButton' { [Lift]::Click($tb.App[0], $tb.App[1]) }
            'Esc' { [Lift]::Move($AppPoint[0], $AppPoint[1]); [Lift]::Key(0x1B) }
        }
        $closed = [Lift]::Sw.ElapsedMilliseconds
        [Lift]::Move($AppPoint[0], $AppPoint[1])
        $dropAt = $null
        while ([Lift]::Sw.ElapsedMilliseconds -lt $closed + $SampleMs) {
            [Lift]::Sample(50)
            if ($null -eq $dropAt -and [Lift]::Band([Lift]::Tray) -eq 1) { $dropAt = [Lift]::Sw.ElapsedMilliseconds - $closed }
        }
        # Pixels settle "is the strip visible behind the taskbar?" better than window state.
        $i = 0
        foreach ($s in [Lift]::TopLevel('astur_taskbar', 0)) { Save-Shot ([Lift]::RectOf($s)) (Join-Path $OutDir "$scenario-strip$i.png"); $i++ }
        $results += [pscustomobject]@{
            Scenario = $scenario
            LiftDroppedAfterMs = if ($null -eq $dropAt) { ">$SampleMs" } else { $dropAt }
            FinalFg = [Lift]::Fg()
        }
        if ([Lift]::StartOpen()) { [Lift]::Key(0x1B) }
    }
} finally {
    if ([Lift]::StartOpen()) { [Lift]::Key(0x1B) }
    [void][Lift]::SetCursorPos($saved.X, $saved.Y)
    if ($QuitAstur -and $astur -and -not (Get-Process astur -ErrorAction SilentlyContinue)) {
        Start-Process (Resolve-Path $AsturExe) -WorkingDirectory (Resolve-Path (Join-Path $PSScriptRoot '..\..')) | Out-Null
        Start-Sleep 3
        [Lift]::Note("restarted Astur: $([Lift]::State())")
    }
    if (-not $notice.HasExited) { Stop-Process -Id $notice.Id }
    Remove-Item -LiteralPath $noticeFile -ErrorAction SilentlyContinue
    $logFile = Join-Path $OutDir ("run-{0:yyyyMMdd-HHmmss}.log" -f (Get-Date))
    [Lift]::Log | Set-Content -LiteralPath $logFile
    $results | Format-Table -AutoSize | Out-String | Write-Host
    Write-Host "log: $logFile  strip screenshots: $OutDir"
}
