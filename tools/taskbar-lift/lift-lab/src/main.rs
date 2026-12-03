//! lift-lab: standalone test app for Explorer's lifted taskbar after Start
//! closes (see the probe README). It draws a magenta strip over the
//! taskbar with the same styles as Astur's `astur_taskbar`, re-asserts it
//! HWND_TOPMOST every 250 ms like `main`, and measures from screen pixels
//! whether the strip is on top or a ghost behind the taskbar.
//!
//! Use Run-LiftLab.ps1 to find driven click targets via UI Automation.

use std::collections::HashMap;
use std::ffi::c_void;
use std::sync::atomic::{
    AtomicBool, AtomicI32, AtomicI64, AtomicIsize, AtomicU32, Ordering::Relaxed,
};
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    None,
    Esc,
    SelfFlip,
    TraySelf,
    WinT,
    LateEsc,
    TrayEsc,
    ClickSelf,
}

enum Fix {
    Esc,
    AfterClose,
    Stop,
}

struct Args {
    mode: Mode,
    drive: Vec<String>,
    start: Option<(i32, i32)>,
    empty: Option<(i32, i32)>,
    app: Option<(i32, i32)>,
    appwin: Option<(i32, i32)>,
    group: Option<(i32, i32)>,
    overflow: Option<(i32, i32)>,
    clock: Option<(i32, i32)>,
    popup_ms: u64,
    clickpt: (i32, i32),
    strip: (i32, i32, i32, i32),
    sample_ms: u64,
    linger_ms: u64,
    seconds: u64,
    fix_delay_ms: u64,
    repeat: usize,
    fast: bool,
    reset: bool,
    out: String,
}

static T0: OnceLock<Instant> = OnceLock::new();
static LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ARGS: OnceLock<Args> = OnceLock::new();
static FIX_TX: OnceLock<Mutex<mpsc::Sender<Fix>>> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);

static TRAY: AtomicIsize = AtomicIsize::new(0);
static TRAY_RECT: [AtomicI32; 4] = [
    AtomicI32::new(0),
    AtomicI32::new(0),
    AtomicI32::new(0),
    AtomicI32::new(0),
];
static STRIP: AtomicIsize = AtomicIsize::new(0);
static SINK: AtomicIsize = AtomicIsize::new(0);
static CLICKWIN: AtomicIsize = AtomicIsize::new(0);
static PREV_APP: AtomicIsize = AtomicIsize::new(0);
static START_OPEN: AtomicBool = AtomicBool::new(false);
static SWALLOW_UP: AtomicBool = AtomicBool::new(false);
static EXPECT_INPUT: AtomicU32 = AtomicU32::new(0);
static LAST_INJECT: AtomicI64 = AtomicI64::new(0);
// Per-scenario timings, ms since T0 (-1 = not yet).
static CLOSE_AT: AtomicI64 = AtomicI64::new(-1);
static DROP_AT: AtomicI64 = AtomicI64::new(-1);
static ONTOP_AT: AtomicI64 = AtomicI64::new(-1);
static FIX_NOTE: Mutex<String> = Mutex::new(String::new());
static NOTICE: AtomicIsize = AtomicIsize::new(0);
static NOTICE_TEXT: Mutex<String> = Mutex::new(String::new());

fn set_notice(s: impl Into<String>) {
    *NOTICE_TEXT.lock().unwrap() = s.into();
    let h = NOTICE.load(Relaxed);
    if h != 0 {
        unsafe {
            let _ = InvalidateRect(hwnd(h), None, TRUE);
        }
    }
}
static CLOSE_FG: Mutex<String> = Mutex::new(String::new());

fn ms() -> i64 {
    T0.get().unwrap().elapsed().as_millis() as i64
}

fn log(s: impl AsRef<str>) {
    let line = format!("{:7}ms {}", ms(), s.as_ref());
    println!("{line}");
    LOG.lock().unwrap().push(line);
}

fn hwnd(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

fn args() -> &'static Args {
    ARGS.get().unwrap()
}

fn parse_args() -> Args {
    let mut a = Args {
        mode: Mode::None,
        drive: Vec::new(),
        start: None,
        empty: None,
        app: None,
        appwin: None,
        group: None,
        overflow: None,
        clock: None,
        popup_ms: 3000,
        clickpt: (4, 4),
        strip: (0, 0, 0, 0),
        sample_ms: 6000,
        linger_ms: 0,
        seconds: 60,
        fix_delay_ms: 150,
        repeat: 1,
        fast: false,
        reset: false,
        out: format!("{}\\lift-lab", std::env::var("TEMP").unwrap_or(".".into())),
    };
    let v: Vec<String> = std::env::args().skip(1).collect();
    let pt = |s: &str| {
        let n: Vec<i32> = s.split(',').map(|x| x.trim().parse().unwrap()).collect();
        assert_eq!(n.len(), 2, "expected x,y");
        Some((n[0], n[1]))
    };
    let mut i = 0;
    while i < v.len() {
        let val = v.get(i + 1).cloned().unwrap_or_default();
        match v[i].as_str() {
            "--mode" => {
                a.mode = match val.as_str() {
                    "none" => Mode::None,
                    "esc" => Mode::Esc,
                    "self" => Mode::SelfFlip,
                    "tray-self" => Mode::TraySelf,
                    "wint" => Mode::WinT,
                    "late-esc" => Mode::LateEsc,
                    "tray-esc" => Mode::TrayEsc,
                    "click-self" => Mode::ClickSelf,
                    m => panic!("unknown mode {m}"),
                }
            }
            "--drive" => a.drive = val.split(',').map(String::from).collect(),
            "--start" => a.start = pt(&val),
            "--empty" => a.empty = pt(&val),
            "--app" => a.app = pt(&val),
            "--appwin" => a.appwin = pt(&val),
            "--group" => a.group = pt(&val),
            "--overflow" => a.overflow = pt(&val),
            "--clock" => a.clock = pt(&val),
            "--popup-ms" => a.popup_ms = val.parse().unwrap(),
            "--clickpt" => a.clickpt = pt(&val).unwrap(),
            "--strip" => {
                let n: Vec<i32> = val.split(',').map(|x| x.trim().parse().unwrap()).collect();
                assert!(
                    n.len() == 4 && n[2] >= 16 && n[3] >= 16,
                    "expected l,t,w,h with room for a 16x16 sample"
                );
                a.strip = (n[0], n[1], n[2], n[3]);
            }
            "--sample-ms" => a.sample_ms = val.parse().unwrap(),
            "--linger-ms" => a.linger_ms = val.parse().unwrap(),
            "--seconds" => a.seconds = val.parse().unwrap(),
            "--fix-delay-ms" => a.fix_delay_ms = val.parse().unwrap(),
            "--fast" | "--reset" => {
                if v[i] == "--fast" {
                    a.fast = true;
                } else {
                    a.reset = true;
                }
                i += 1;
                continue;
            }
            "--repeat" => a.repeat = val.parse().unwrap(),
            "--out" => a.out = val,
            f => panic!("unknown flag {f}"),
        }
        i += 2;
    }
    if a.reset || !a.drive.is_empty() {
        assert!(
            a.appwin.is_some(),
            "--appwin x,y is required for input-driven runs"
        );
    }
    if !a.drive.is_empty() {
        assert!(
            a.repeat > 0 && a.start.is_some(),
            "--drive needs --start x,y and at least one repeat"
        );
    }
    for sc in &a.drive {
        let (point, flag) = match sc.as_str() {
            "EmptyTaskbar" | "RightClick" => (a.empty, "--empty"),
            "AppButton" => (a.app, "--app"),
            "GroupPreview" => (a.group, "--group"),
            "TrayOverflow" => (a.overflow, "--overflow"),
            "Clock" => (a.clock, "--clock"),
            "StartButton" | "Esc" | "EscOnTaskbar" => continue,
            _ => panic!("unknown scenario {sc}"),
        };
        assert!(point.is_some(), "{sc} needs {flag} x,y");
    }
    a.drive = (0..a.repeat).flat_map(|_| a.drive.clone()).collect();
    a
}

// ---- window facts ------------------------------------------------------------

type GetWindowBandFn = unsafe extern "system" fn(HWND, *mut u32) -> BOOL;

fn band(h: HWND) -> u32 {
    static F: OnceLock<Option<GetWindowBandFn>> = OnceLock::new();
    let f = F.get_or_init(|| unsafe {
        let m = GetModuleHandleW(w!("user32.dll")).ok()?;
        GetProcAddress(m, s!("GetWindowBand")).map(|p| std::mem::transmute(p))
    });
    let mut b = 0;
    if let Some(f) = f {
        unsafe {
            let _ = f(h, &mut b);
        }
    }
    b
}

fn class(h: HWND) -> String {
    let mut buf = [0u16; 128];
    let n = unsafe { GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn proc_name(h: HWND) -> String {
    thread_local!(static CACHE: std::cell::RefCell<HashMap<u32, String>> = Default::default());
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(h, Some(&mut pid)) };
    CACHE.with(|c| {
        c.borrow_mut()
            .entry(pid)
            .or_insert_with(|| unsafe {
                let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
                    return "?".into();
                };
                let mut buf = [0u16; 512];
                let mut n = buf.len() as u32;
                let r = QueryFullProcessImageNameW(
                    p,
                    PROCESS_NAME_WIN32,
                    PWSTR(buf.as_mut_ptr()),
                    &mut n,
                );
                let _ = CloseHandle(p);
                if r.is_err() {
                    return "?".into();
                }
                let path = String::from_utf16_lossy(&buf[..n as usize]);
                let file = path.rsplit('\\').next().unwrap_or("?");
                file.trim_end_matches(".exe").to_string()
            })
            .clone()
    })
}

fn describe(h: HWND) -> String {
    if h.0.is_null() {
        return "none".into();
    }
    if h.0 as isize == SINK.load(Relaxed) {
        return "lab-sink".into();
    }
    format!("{}/{}", proc_name(h), class(h))
}

fn is_start(desc: &str) -> bool {
    desc.starts_with("SearchHost/") || desc.starts_with("StartMenuExperienceHost/")
}

fn enumerated(target: HWND) -> bool {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let s = &mut *(l.0 as *mut (HWND, bool));
        if h == s.0 {
            s.1 = true;
            return FALSE;
        }
        TRUE
    }
    let mut s = (target, false);
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut s as *mut _ as isize));
    }
    s.1
}

/// Every shown (visible, uncloaked, non-empty) top-level shell window other
/// than the taskbars and desktop, as "proc/class@l,t-r,b". For finding which
/// windows taskbar flyouts and menus use.
fn shell_popups() -> Vec<String> {
    unsafe extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        let out = &mut *(l.0 as *mut Vec<String>);
        if !IsWindowVisible(h).as_bool() {
            return TRUE;
        }
        let d = describe(h);
        let shell = [
            "explorer/",
            "ShellExperienceHost/",
            "ShellHost/",
            "SearchHost/",
            "StartMenuExperienceHost/",
        ];
        if !shell.iter().any(|p| d.starts_with(p)) {
            return TRUE;
        }
        let c = class(h);
        if matches!(
            c.as_str(),
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW" | "CabinetWClass"
        ) {
            return TRUE;
        }
        let mut cloaked = 0u32;
        let _ = windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
            h,
            windows::Win32::Graphics::Dwm::DWMWA_CLOAKED,
            &mut cloaked as *mut _ as *mut c_void,
            4,
        );
        let mut r = RECT::default();
        let _ = GetWindowRect(h, &mut r);
        if cloaked == 0 && r.right - r.left > 1 && r.bottom - r.top > 1 {
            out.push(format!("{d}@{},{}-{},{}", r.left, r.top, r.right, r.bottom));
        }
        TRUE
    }
    let mut out = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut out as *mut _ as isize));
    }
    out
}

// ---- screen pixels -----------------------------------------------------------

/// Mean "magenta-ness" (R+B)/2 - G of a 16x16 patch at the strip's centre, as
/// composed on screen. ~255 = strip on top; a mid value = seen through the
/// taskbar (ghost); ~0 = not visible.
fn strip_metric() -> i32 {
    const N: i32 = 16;
    let (l, t, w, h) = args().strip;
    let (x, y) = (l + w / 2 - N / 2, t + h / 2 - N / 2);
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(screen);
        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: N,
                biHeight: -N,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let Ok(bmp) = CreateDIBSection(screen, &bi, DIB_RGB_COLORS, &mut bits, None, 0) else {
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return -1;
        };
        let old = SelectObject(mem, bmp);
        let _ = BitBlt(mem, 0, 0, N, N, screen, x, y, SRCCOPY);
        let _ = GdiFlush();
        let px = std::slice::from_raw_parts(bits as *const u32, (N * N) as usize);
        let mut sum = 0i64;
        for &p in px {
            let (r, g, b) = (
                ((p >> 16) & 255) as i64,
                ((p >> 8) & 255) as i64,
                (p & 255) as i64,
            );
            sum += (r + b) / 2 - g;
        }
        SelectObject(mem, old);
        let _ = DeleteObject(bmp);
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        (sum / (N * N) as i64) as i32
    }
}

fn strip_state(m: i32) -> &'static str {
    match m {
        200.. => "ON-TOP",
        25..=199 => "GHOST",
        _ => "hidden",
    }
}

// ---- input -------------------------------------------------------------------

fn input_tick() -> u32 {
    let mut li = LASTINPUTINFO {
        cbSize: 8,
        dwTime: 0,
    };
    unsafe {
        let _ = GetLastInputInfo(&mut li);
    }
    li.dwTime
}

fn injected() {
    LAST_INJECT.store(ms(), Relaxed);
    thread::sleep(Duration::from_millis(5));
    EXPECT_INPUT.store(input_tick(), Relaxed);
}

fn send(inputs: &[INPUT]) {
    LAST_INJECT.store(ms(), Relaxed);
    unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32) };
}

fn key_input(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: if up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                ..Default::default()
            },
        },
    }
}

fn key(vk: VIRTUAL_KEY) {
    send(&[key_input(vk, false), key_input(vk, true)]);
    injected();
}

fn mouse_button(flags: MOUSE_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

/// Absolute move in virtual-desktop units. In the same SendInput batch as the
/// button events, so a real mouse move cannot land between them.
fn mouse_abs(p: (i32, i32)) -> INPUT {
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: ((p.0 - vx) as i64 * 65535 / (vw - 1).max(1) as i64) as i32,
                dy: ((p.1 - vy) as i64 * 65535 / (vh - 1).max(1) as i64) as i32,
                dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                ..Default::default()
            },
        },
    }
}

fn move_to(p: (i32, i32)) {
    unsafe {
        let _ = SetCursorPos(p.0, p.1);
    }
    injected();
}

fn click(p: (i32, i32)) {
    click_btn(p, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP);
}

fn right_click(p: (i32, i32)) {
    click_btn(p, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP);
}

fn click_btn(p: (i32, i32), down: MOUSE_EVENT_FLAGS, up: MOUSE_EVENT_FLAGS) {
    unsafe {
        let _ = SetCursorPos(p.0, p.1);
    }
    thread::sleep(Duration::from_millis(60));
    send(&[mouse_button(down)]);
    thread::sleep(Duration::from_millis(40));
    send(&[mouse_button(up)]);
    injected();
}

// ---- foreground tricks -------------------------------------------------------

/// SetForegroundWindow with this thread attached to the current foreground
/// thread's input queue (the PowerShell probe's trick).
fn force_fg(target: HWND) -> bool {
    unsafe {
        let me = GetCurrentThreadId();
        let fg_thread = GetWindowThreadProcessId(GetForegroundWindow(), None);
        let attached = fg_thread != me && AttachThreadInput(me, fg_thread, true).as_bool();
        let ok = SetForegroundWindow(target).as_bool();
        if attached {
            let _ = AttachThreadInput(me, fg_thread, false);
        }
        ok
    }
}

fn fg_desc() -> String {
    describe(unsafe { GetForegroundWindow() })
}

fn tray() -> HWND {
    hwnd(TRAY.load(Relaxed))
}

fn note_fix(s: String) {
    log(format!("FIX {s}"));
    status(&s);
    let mut n = FIX_NOTE.lock().unwrap();
    if !n.is_empty() {
        n.push_str("; ");
    }
    n.push_str(&s);
}

/// Passive runs: show the latest event on the notice so the user can match it
/// to what they saw.
fn status(s: &str) {
    let a = args();
    if a.drive.is_empty() {
        let s: String = s.chars().take(150).collect();
        set_notice(format!(
            "lift-lab watching (mode {:?}). Use Start yourself.\n{s}",
            a.mode
        ));
    }
}

fn button_down() -> bool {
    unsafe {
        GetAsyncKeyState(VK_LBUTTON.0 as i32) < 0 || GetAsyncKeyState(VK_RBUTTON.0 as i32) < 0
    }
}

/// A taskbar popup (thumbnail previews, tray overflow, calendar, jump list)
/// is up: it takes the foreground itself, or shows as a shell popup window.
fn popup_up() -> Option<String> {
    let d = fg_desc();
    let fg_popup = (d.starts_with("explorer/")
        && !matches!(
            &d[9..],
            "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Progman" | "WorkerW"
        ))
        || d.starts_with("ShellExperienceHost/");
    if fg_popup {
        return Some(d);
    }
    shell_popups().into_iter().next()
}

fn after_close_fix(mode: Mode) {
    thread::sleep(Duration::from_millis(args().fix_delay_ms));
    if STOP.load(Relaxed) {
        return;
    }
    if mode == Mode::ClickSelf {
        // Start closes on button-down, but the taskbar opens its popups on
        // button-up: wait for the release, or we pre-empt the popup.
        let t = ms();
        while button_down() && ms() - t < 10_000 {
            if STOP.load(Relaxed) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if button_down() {
            note_fix("skipped: a mouse button is still down".into());
            return;
        }
        if ms() - t > 10 {
            thread::sleep(Duration::from_millis(args().fix_delay_ms));
            log(format!("FIX waited {}ms for button release", ms() - t));
        }
        // A taskbar popup keeps the taskbar lifted on purpose; our click
        // would dismiss it. Wait for it to close, then decide.
        let t = ms();
        let mut seen = None;
        while let Some(p) = popup_up() {
            if STOP.load(Relaxed) {
                return;
            }
            if seen.is_none() {
                status(&format!("popup open ({p}): waiting for it to close"));
            }
            seen.get_or_insert(p);
            if START_OPEN.load(Relaxed) || ms() - t > 60_000 {
                note_fix("skipped: Start reopened or the popup is still open".into());
                return;
            }
            thread::sleep(Duration::from_millis(20));
        }
        if let Some(p) = seen {
            thread::sleep(Duration::from_millis(args().fix_delay_ms));
            log(format!(
                "FIX waited {}ms for popup {p}; band now {}",
                ms() - t,
                band(tray())
            ));
        }
        if START_OPEN.load(Relaxed) {
            note_fix("Start reopened; left to its own close".into());
            return;
        }
    }
    if band(tray()) == 1 {
        note_fix(format!("not needed (band 1 at +{}ms)", args().fix_delay_ms));
        return;
    }
    let prev = hwnd(PREV_APP.load(Relaxed));
    let sink = hwnd(SINK.load(Relaxed));
    let t0 = ms();
    match mode {
        Mode::SelfFlip | Mode::TraySelf => {
            let mut steps = Vec::new();
            if mode == Mode::TraySelf {
                let ok = force_fg(tray());
                thread::sleep(Duration::from_millis(50));
                steps.push(format!(
                    "tray:{} fg={} band={}",
                    ok,
                    fg_desc(),
                    band(tray())
                ));
            }
            let ok = force_fg(sink);
            thread::sleep(Duration::from_millis(30));
            steps.push(format!(
                "sink:{} fg={} band={}",
                ok,
                fg_desc(),
                band(tray())
            ));
            let ok = unsafe { SetForegroundWindow(prev).as_bool() };
            thread::sleep(Duration::from_millis(30));
            steps.push(format!(
                "prev({}):{} fg={} band={}",
                describe(prev),
                ok,
                fg_desc(),
                band(tray())
            ));
            note_fix(format!("{} [{}ms]", steps.join(" -> "), ms() - t0));
        }
        Mode::WinT => {
            send(&[
                key_input(VK_LWIN, false),
                key_input(VIRTUAL_KEY(b'T' as u16), false),
                key_input(VIRTUAL_KEY(b'T' as u16), true),
                key_input(VK_LWIN, true),
            ]);
            injected();
            thread::sleep(Duration::from_millis(150));
            let a = format!("win+t fg={} band={}", fg_desc(), band(tray()));
            key(VK_ESCAPE);
            thread::sleep(Duration::from_millis(100));
            note_fix(format!(
                "{a} -> esc fg={} band={} [{}ms]",
                fg_desc(),
                band(tray()),
                ms() - t0
            ));
        }
        Mode::LateEsc | Mode::TrayEsc => {
            let mut a = String::new();
            if mode == Mode::TrayEsc {
                let ok = force_fg(tray());
                thread::sleep(Duration::from_millis(50));
                a = format!("tray:{ok} fg={} band={} -> ", fg_desc(), band(tray()));
            }
            key(VK_ESCAPE);
            thread::sleep(Duration::from_millis(100));
            note_fix(format!(
                "{a}esc fg={} band={} [{}ms]",
                fg_desc(),
                band(tray()),
                ms() - t0
            ));
        }
        Mode::ClickSelf => {
            // Activate the taskbar, click the lab's own window and return focus.
            if !unsafe { IsWindow(prev).as_bool() } {
                note_fix("skipped: no previous app to restore".into());
                return;
            }
            let cw = hwnd(CLICKWIN.load(Relaxed));
            let p = args().clickpt;
            let mut steps = Vec::new();
            for attempt in 1..=3 {
                if STOP.load(Relaxed) {
                    return;
                }
                if START_OPEN.load(Relaxed) || button_down() || popup_up().is_some() {
                    note_fix("stopped: Start, a popup, or a mouse press is active".into());
                    return;
                }
                // Do not inject at a point covered by another window.
                let ready = unsafe {
                    SetWindowPos(
                        cw,
                        HWND_TOPMOST,
                        p.0 - 2,
                        p.1 - 2,
                        4,
                        4,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    )
                    .is_ok()
                        && WindowFromPoint(POINT { x: p.0, y: p.1 }) == cw
                };
                if !ready {
                    unsafe {
                        let _ = ShowWindow(cw, SW_HIDE);
                    }
                    note_fix("stopped: the lab click target is not reachable".into());
                    return;
                }
                let tray_ok = force_fg(tray());
                thread::sleep(Duration::from_millis(15));
                let a = format!(
                    "#{attempt} tray:{tray_ok} fg={} band={}",
                    fg_desc(),
                    band(tray())
                );
                let mut saved = POINT::default();
                let landed = unsafe {
                    let _ = GetCursorPos(&mut saved);
                    send(&[
                        mouse_abs(p),
                        mouse_button(MOUSEEVENTF_LEFTDOWN),
                        mouse_button(MOUSEEVENTF_LEFTUP),
                    ]);
                    injected();
                    // Keep the cursor at the click point until the click has
                    // actually activated our window, else it may hit-test
                    // wherever the cursor went back to.
                    let t = ms();
                    while GetForegroundWindow() != cw && ms() - t < 150 {
                        thread::sleep(Duration::from_millis(2));
                    }
                    let landed = GetForegroundWindow() == cw;
                    send(&[mouse_abs((saved.x, saved.y))]);
                    let _ = SetCursorPos(saved.x, saved.y);
                    landed
                };
                thread::sleep(Duration::from_millis(15));
                let b = format!(
                    "click landed:{landed} fg={} band={}",
                    fg_desc(),
                    band(tray())
                );
                // Try to return focus even when Windows refuses the plain call.
                let mut ok = unsafe { SetForegroundWindow(prev).as_bool() };
                if !ok || unsafe { GetForegroundWindow() } != prev {
                    ok = force_fg(prev);
                }
                unsafe {
                    let _ = ShowWindow(cw, SW_HIDE);
                }
                thread::sleep(Duration::from_millis(30));
                let bd = band(tray());
                steps.push(format!(
                    "{a} -> {b} -> prev({}):{ok} fg={} band={bd}",
                    describe(prev),
                    fg_desc()
                ));
                if bd == 1 {
                    break;
                }
            }
            let outcome = if band(tray()) == 1 {
                format!("fixed after {} click(s)", steps.len())
            } else {
                "STILL LIFTED after 3 clicks".to_string()
            };
            note_fix(format!(
                "{outcome} [{}ms]: {}",
                ms() - t0,
                steps.join(" | ")
            ));
        }
        _ => {}
    }
}

fn fix_worker(rx: mpsc::Receiver<Fix>) {
    unsafe {
        // AttachThreadInput needs this thread to have a message queue.
        let mut m = MSG::default();
        let _ = PeekMessageW(&mut m, None, 0, 0, PM_NOREMOVE);
    }
    for f in rx {
        match f {
            Fix::Stop => break,
            _ if STOP.load(Relaxed) => continue,
            Fix::Esc => {
                key(VK_ESCAPE);
                note_fix("swallowed taskbar click, sent Esc".into());
            }
            Fix::AfterClose => after_close_fix(args().mode),
        }
    }
}

fn fix(f: Fix) {
    let _ = FIX_TX.get().unwrap().lock().unwrap().send(f);
}

// ---- hook --------------------------------------------------------------------

static LAST_INPUT: Mutex<String> = Mutex::new(String::new());

fn in_tray(p: POINT) -> bool {
    let r = TRAY_RECT.each_ref().map(|v| v.load(Relaxed));
    p.x >= r[0] && p.x < r[2] && p.y >= r[1] && p.y < r[3]
}

fn record_input(s: String) {
    *LAST_INPUT.lock().unwrap() = format!("{s} @{}ms", ms());
}

unsafe extern "system" fn key_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 && matches!(w.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN) {
        let k = &*(l.0 as *const KBDLLHOOKSTRUCT);
        let name = match k.vkCode {
            0x1B => "Esc",
            0x5B | 0x5C => "Win",
            _ => return CallNextHookEx(None, code, w, l),
        };
        let inj = if k.flags.0 & LLKHF_INJECTED.0 != 0 {
            " (injected)"
        } else {
            ""
        };
        record_input(format!("key {name}{inj}"));
    }
    CallNextHookEx(None, code, w, l)
}

unsafe extern "system" fn mouse_proc(code: i32, w: WPARAM, l: LPARAM) -> LRESULT {
    if code >= 0 && matches!(w.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN) {
        let m = &*(l.0 as *const MSLLHOOKSTRUCT);
        let b = if w.0 as u32 == WM_LBUTTONDOWN {
            "left"
        } else {
            "right"
        };
        let at = if in_tray(m.pt) {
            "taskbar"
        } else {
            "elsewhere"
        };
        let inj = if m.flags & LLMHF_INJECTED != 0 {
            " (injected)"
        } else {
            ""
        };
        record_input(format!("{b} click {},{} {at}{inj}", m.pt.x, m.pt.y));
    }
    if code >= 0 && args().mode == Mode::Esc {
        let m = &*(l.0 as *const MSLLHOOKSTRUCT);
        let msg = w.0 as u32;
        if msg == WM_LBUTTONDOWN && START_OPEN.load(Relaxed) && in_tray(m.pt) {
            SWALLOW_UP.store(true, Relaxed);
            fix(Fix::Esc);
            return LRESULT(1);
        }
        if msg == WM_LBUTTONUP && SWALLOW_UP.swap(false, Relaxed) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, w, l)
}

// ---- monitor -----------------------------------------------------------------

fn monitor(stop: &AtomicBool) {
    let mut prev_line = String::new();
    let mut prev_pops = String::new();
    let mut was_open = false;
    let mut last_band = 0;
    let mut last_state = "";
    while !stop.load(Relaxed) {
        let tick = input_tick();
        if tick != EXPECT_INPUT.load(Relaxed) {
            EXPECT_INPUT.store(tick, Relaxed);
            // Our own injections land just before injected() records them.
            if !args().drive.is_empty() && ms() - LAST_INJECT.load(Relaxed) > 200 {
                log("** USER INPUT detected: results after this are suspect");
            }
        }
        let fg = unsafe { GetForegroundWindow() };
        let desc = describe(fg);
        let open = is_start(&desc);
        START_OPEN.store(open, Relaxed);
        let t = tray();
        let fgv = fg.0 as isize;
        if !open
            && fgv != t.0 as isize
            && fgv != SINK.load(Relaxed)
            && fgv != STRIP.load(Relaxed)
            && !fg.0.is_null()
            && !desc.starts_with("explorer/")
            && !desc.starts_with("lift-lab/")
            && !desc.starts_with("ShellExperienceHost/")
            && !desc.starts_with("ShellHost/")
        {
            PREV_APP.store(fgv, Relaxed);
        }
        let b = band(t);
        let e = enumerated(t);
        let m = strip_metric();
        let st = strip_state(m);
        let now = ms();
        if was_open && !open {
            CLOSE_AT.store(now, Relaxed);
            *CLOSE_FG.lock().unwrap() = desc.clone();
            let by = LAST_INPUT.lock().unwrap().clone();
            log(format!(
                "** Start closed (fg={desc}); last observed input: {by}"
            ));
            status(&format!("Start closed. Last observed input: {by}"));
            if matches!(
                args().mode,
                Mode::SelfFlip
                    | Mode::TraySelf
                    | Mode::WinT
                    | Mode::LateEsc
                    | Mode::TrayEsc
                    | Mode::ClickSelf
            ) {
                fix(Fix::AfterClose);
            }
        }
        if args().fast && b == 1 && (last_band != 1 || (was_open && !open)) {
            // Re-assert the strip the moment the lift is seen gone, instead
            // of waiting for the 250 ms timer.
            unsafe {
                let _ = PostMessageW(hwnd(STRIP.load(Relaxed)), WM_TIMER, WPARAM(1), LPARAM(0));
            }
        }
        let close = CLOSE_AT.load(Relaxed);
        if close >= 0 && b == 1 && last_band != 1 && DROP_AT.load(Relaxed) < 0 {
            DROP_AT.store(now, Relaxed);
            log(format!("** lift dropped +{}ms after close", now - close));
        }
        if close >= 0 && st == "ON-TOP" && last_state != "ON-TOP" && ONTOP_AT.load(Relaxed) < 0 {
            ONTOP_AT.store(now, Relaxed);
            log(format!("** strip on top +{}ms after close", now - close));
        }
        let pops = shell_popups().join(" ");
        if pops != prev_pops {
            log(format!("popups: [{pops}]"));
            prev_pops = pops;
        }
        let line = format!("fg={desc} band={b} enum={} strip={st}", e as u8);
        if line != prev_line {
            log(format!("{line} (m={m})"));
            prev_line = line;
        }
        was_open = open;
        last_band = b;
        last_state = st;
        thread::sleep(Duration::from_millis(10));
    }
}

// ---- driver ------------------------------------------------------------------

/// Measured 2026-12-01: make the taskbar the real foreground, then a real
/// click on an app deactivates it and Explorer drops band 6 within 20 ms.
fn reset_lift() -> bool {
    if band(tray()) == 1 {
        return true;
    }
    force_fg(tray());
    thread::sleep(Duration::from_millis(100));
    click(args().appwin.unwrap());
    thread::sleep(Duration::from_millis(300));
    band(tray()) == 1
}

struct Row {
    scenario: String,
    drop: String,
    ontop: String,
    close_fg: String,
    fg: String,
    fix: String,
}

fn since_close(at: i64) -> String {
    let c = CLOSE_AT.load(Relaxed);
    if at < 0 || c < 0 {
        format!(">{}", args().sample_ms)
    } else {
        format!("{}", at - c)
    }
}

fn drive() -> Vec<Row> {
    let a = args();
    let appwin = a.appwin.unwrap();
    let start = a.start.unwrap();
    let mut rows = Vec::new();
    for (n, sc) in a.drive.iter().enumerate() {
        log(format!("=== {sc} (mode {:?})", a.mode));
        set_notice(format!(
            "lift-lab test running: please don't touch the mouse or keyboard.\nmode {:?}, scenario {} of {}: {sc}",
            a.mode,
            n + 1,
            a.drive.len()
        ));
        move_to(appwin);
        if !reset_lift() {
            log("WARNING: could not reset lift; skipping");
            continue;
        }
        thread::sleep(Duration::from_millis(800));
        CLOSE_AT.store(-1, Relaxed);
        DROP_AT.store(-1, Relaxed);
        ONTOP_AT.store(-1, Relaxed);
        FIX_NOTE.lock().unwrap().clear();
        log("** open Start");
        click(start);
        thread::sleep(Duration::from_millis(1500));
        if !START_OPEN.load(Relaxed) {
            log(format!(
                "WARNING: Start not foreground (fg={}); skipping",
                fg_desc()
            ));
            key(VK_ESCAPE);
            continue;
        }
        log(format!("** close via {sc}"));
        let issued = ms();
        match sc.as_str() {
            "StartButton" => click(start),
            "EmptyTaskbar" => click(a.empty.unwrap()),
            "AppButton" => click(a.app.unwrap()),
            "Esc" => {
                move_to(appwin);
                key(VK_ESCAPE);
            }
            // Cursor stays on the Start button, as after a real Start-button open.
            "EscOnTaskbar" => key(VK_ESCAPE),
            // Taskbar popups: open one with Start open, leave it up (cursor
            // still on it), then dismiss with Esc. The popups log shows the
            // windows it used; band/strip lines show what the lift did.
            "GroupPreview" | "RightClick" | "TrayOverflow" | "Clock" => {
                match sc.as_str() {
                    "GroupPreview" => click(a.group.unwrap()),
                    "RightClick" => right_click(a.empty.unwrap()),
                    "TrayOverflow" => click(a.overflow.unwrap()),
                    _ => click(a.clock.unwrap()),
                }
                thread::sleep(Duration::from_millis(a.popup_ms));
                log(format!(
                    "** dismiss popup via Esc (fg={} band={})",
                    fg_desc(),
                    band(tray())
                ));
                key(VK_ESCAPE);
                thread::sleep(Duration::from_millis(300));
                let fg = unsafe { GetForegroundWindow() };
                let mut cloaked = 0u32;
                let mut r = RECT::default();
                unsafe {
                    let _ = windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                        fg,
                        windows::Win32::Graphics::Dwm::DWMWA_CLOAKED,
                        &mut cloaked as *mut _ as *mut c_void,
                        4,
                    );
                    let _ = GetWindowRect(fg, &mut r);
                }
                log(format!(
                    "** after dismiss fg={} cloaked={cloaked} visible={} rect={},{}-{},{}",
                    describe(fg),
                    unsafe { IsWindowVisible(fg).as_bool() },
                    r.left,
                    r.top,
                    r.right,
                    r.bottom
                ));
            }
            s => panic!("unknown scenario {s}"),
        }
        if a.linger_ms > 0 {
            thread::sleep(Duration::from_millis(a.linger_ms));
        }
        move_to(appwin);
        while ms() < issued + a.sample_ms as i64 {
            thread::sleep(Duration::from_millis(50));
        }
        rows.push(Row {
            scenario: sc.clone(),
            drop: since_close(DROP_AT.load(Relaxed)),
            ontop: since_close(ONTOP_AT.load(Relaxed)),
            close_fg: std::mem::take(&mut *CLOSE_FG.lock().unwrap()),
            fg: fg_desc(),
            fix: FIX_NOTE.lock().unwrap().clone(),
        });
        if START_OPEN.load(Relaxed) {
            key(VK_ESCAPE);
        }
    }
    // Leave the taskbar unlifted: UIA can't locate targets on a lifted one.
    move_to(appwin);
    reset_lift();
    rows
}

// ---- windows -----------------------------------------------------------------

unsafe extern "system" fn strip_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let brush = CreateSolidBrush(COLORREF(0x00FF00FF));
            FillRect(dc, &ps.rcPaint, brush);
            let _ = DeleteObject(brush);
            let _ = EndPaint(h, &ps);
            LRESULT(0)
        }
        WM_TIMER => {
            // Mirror `main`'s 250 ms taskbars_sync re-assert.
            let (l, t, w, hh) = args().strip;
            let _ = SetWindowPos(
                h,
                HWND_TOPMOST,
                l,
                t,
                w,
                hh,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            LRESULT(0)
        }
        _ => DefWindowProcW(h, msg, w, l),
    }
}

unsafe extern "system" fn sink_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    DefWindowProcW(h, msg, w, l)
}

unsafe extern "system" fn notice_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(h, &mut ps);
        let mut r = RECT::default();
        let _ = GetClientRect(h, &mut r);
        let brush = CreateSolidBrush(COLORREF(0x00282828));
        FillRect(dc, &r, brush);
        let _ = DeleteObject(brush);
        let font = CreateFontW(44, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, w!("Segoe UI"));
        let old = SelectObject(dc, font);
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(0x00FFFFFF));
        let mut text: Vec<u16> = NOTICE_TEXT.lock().unwrap().encode_utf16().collect();
        let mut tr = RECT {
            left: r.left + 30,
            top: r.top + 30,
            right: r.right - 30,
            bottom: r.bottom - 30,
        };
        DrawTextW(dc, &mut text, &mut tr, DT_LEFT | DT_WORDBREAK);
        SelectObject(dc, old);
        let _ = DeleteObject(font);
        let _ = EndPaint(h, &ps);
        return LRESULT(0);
    }
    DefWindowProcW(h, msg, w, l)
}

fn main() {
    T0.set(Instant::now()).unwrap();
    let mut a = parse_args();
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let t = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).expect("no Shell_TrayWnd");
        TRAY.store(t.0 as isize, Relaxed);
        let mut r = RECT::default();
        GetWindowRect(t, &mut r).expect("could not locate the taskbar rectangle");
        if a.strip.2 == 0 {
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            assert!(
                w >= 16 && h >= 16,
                "show the taskbar before running the lab"
            );
            let sw = (w - 8).clamp(16, 80);
            let sh = (h - 8).clamp(16, 80);
            a.strip = if h > w {
                (r.left + (w - sw) / 2, r.top + (h - sh) / 12, sw, sh)
            } else {
                (r.left + (w - sw) / 12, r.top + (h - sh) / 2, sw, sh)
            };
        }
        ARGS.set(a).ok();
        let a = args();
        for (slot, v) in TRAY_RECT.iter().zip([r.left, r.top, r.right, r.bottom]) {
            slot.store(v, Relaxed);
        }
        let inst = HINSTANCE(GetModuleHandleW(None).unwrap().0);
        let wc = WNDCLASSW {
            lpfnWndProc: Some(strip_proc),
            hInstance: inst,
            lpszClassName: w!("lift_lab_strip"),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let sc = WNDCLASSW {
            lpfnWndProc: Some(sink_proc),
            hInstance: inst,
            lpszClassName: w!("lift_lab_sink"),
            ..Default::default()
        };
        RegisterClassW(&sc);
        let (l, tp, w, h) = a.strip;
        // Same styles as Astur's astur_taskbar overlay.
        let strip = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            w!("lift_lab_strip"),
            w!("lift-lab strip"),
            WS_POPUP,
            l,
            tp,
            w,
            h,
            None,
            None,
            inst,
            None,
        )
        .unwrap();
        STRIP.store(strip.0 as isize, Relaxed);
        let _ = SetWindowPos(
            strip,
            HWND_TOPMOST,
            l,
            tp,
            w,
            h,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
        SetTimer(strip, 1, 250, None);
        // Hidden focus target, like Astur's astur_sink.
        let sink = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("lift_lab_sink"),
            w!("lift-lab sink"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            inst,
            None,
        )
        .unwrap();
        SINK.store(sink.0 as isize, Relaxed);
        // Click target for click-self: nearly invisible, activatable.
        let clickwin = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_LAYERED,
            w!("lift_lab_sink"),
            w!("lift-lab click"),
            WS_POPUP,
            0,
            0,
            4,
            4,
            None,
            None,
            inst,
            None,
        )
        .unwrap();
        let _ = SetLayeredWindowAttributes(clickwin, COLORREF(0), 1, LWA_ALPHA);
        CLICKWIN.store(clickwin.0 as isize, Relaxed);
        let nc = WNDCLASSW {
            lpfnWndProc: Some(notice_proc),
            hInstance: inst,
            lpszClassName: w!("lift_lab_notice"),
            ..Default::default()
        };
        RegisterClassW(&nc);
        set_notice(if a.drive.is_empty() && !a.reset {
            let input = if a.mode == Mode::None {
                "Observation only. No injected input."
            } else {
                "Experimental fix mode may inject input."
            };
            format!(
                "lift-lab watching (mode {:?}) for {} s.\n{input}",
                a.mode, a.seconds,
            )
        } else {
            format!(
                "lift-lab test running: please don't touch the mouse or keyboard.\nmode {:?}, starting",
                a.mode
            )
        });
        // Click-through (layered + transparent), never activated: it must not
        // change what Explorer sees.
        let notice = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT,
            w!("lift_lab_notice"),
            w!("lift-lab notice"),
            WS_POPUP,
            100,
            100,
            (GetSystemMetrics(SM_CXSCREEN) - 200).clamp(320, 1300),
            180,
            None,
            None,
            inst,
            None,
        )
        .unwrap();
        let _ = SetLayeredWindowAttributes(notice, COLORREF(0), 235, LWA_ALPHA);
        NOTICE.store(notice.0 as isize, Relaxed);
        let _ = ShowWindow(notice, SW_SHOWNOACTIVATE);
        let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), inst, 0).unwrap();
        let khook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(key_proc), inst, 0).unwrap();

        log(format!(
            "lift-lab mode={:?} tray={:?} rect={},{},{},{} strip={:?} drive={:?}",
            a.mode, t.0, r.left, r.top, r.right, r.bottom, a.strip, a.drive
        ));

        let (tx, rx) = mpsc::channel();
        FIX_TX.set(Mutex::new(tx)).ok();
        let worker = thread::spawn(move || fix_worker(rx));
        let mon = thread::spawn(|| monitor(&STOP));
        let main_tid = GetCurrentThreadId();
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(500));
            let reset_ok = if args().reset {
                let mut saved = POINT::default();
                let saved_ok = GetCursorPos(&mut saved).is_ok();
                let ok = reset_lift();
                log(format!("reset lift: {ok}"));
                if saved_ok {
                    let _ = SetCursorPos(saved.x, saved.y);
                }
                ok
            } else {
                true
            };
            let rows = if !reset_ok {
                Vec::new()
            } else if args().drive.is_empty() {
                thread::sleep(Duration::from_secs(args().seconds));
                Vec::new()
            } else {
                let mut saved = POINT::default();
                let _ = GetCursorPos(&mut saved);
                let rows = drive();
                let _ = SetCursorPos(saved.x, saved.y);
                rows
            };
            STOP.store(true, Relaxed);
            fix(Fix::Stop);
            worker.join().expect("fix worker panicked");
            let _ = PostThreadMessageW(
                main_tid,
                WM_QUIT,
                WPARAM(usize::from(!reset_ok)),
                LPARAM(Box::into_raw(Box::new(rows)) as isize),
            );
        });

        let mut msg = MSG::default();
        let mut rows: Vec<Row> = Vec::new();
        loop {
            let r = GetMessageW(&mut msg, None, 0, 0);
            if r.0 == 0 {
                if msg.lParam.0 != 0 {
                    rows = *Box::from_raw(msg.lParam.0 as *mut Vec<Row>);
                }
                break;
            }
            if r.0 == -1 {
                break;
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        STOP.store(true, Relaxed);
        let _ = mon.join();
        let _ = UnhookWindowsHookEx(hook);
        let _ = UnhookWindowsHookEx(khook);
        let _ = DestroyWindow(strip);
        let _ = DestroyWindow(sink);
        let _ = DestroyWindow(clickwin);
        let _ = DestroyWindow(notice);

        if !rows.is_empty() {
            let mut out = format!(
                "\nmode {:?} fast={}\n{:<14} {:>9} {:>9}  {:<34} {:<34} {}\n",
                a.mode, a.fast, "scenario", "drop ms", "ontop ms", "fg at close", "final fg", "fix"
            );
            for r in &rows {
                out += &format!(
                    "{:<14} {:>9} {:>9}  {:<34} {:<34} {}\n",
                    r.scenario, r.drop, r.ontop, r.close_fg, r.fg, r.fix
                );
            }
            print!("{out}");
            LOG.lock().unwrap().push(out);
        }
        std::fs::create_dir_all(&a.out).expect("could not create the log directory");
        let file = format!("{}\\run-{:?}-{}.log", a.out, a.mode, std::process::id());
        std::fs::write(&file, LOG.lock().unwrap().join("\n")).expect("could not write the log");
        println!("log: {file}");
        if msg.wParam.0 != 0 || msg.message != WM_QUIT {
            std::process::exit(1);
        }
    }
}
