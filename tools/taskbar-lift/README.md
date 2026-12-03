# Explorer taskbar lift lab

On Windows 11, the Astur workspace strip can show faintly through the taskbar after Start or Quick Settings closes. The goal is to restore the strip when the shell UI closes. Ghosting while that UI is open is acceptable. These probes are standalone; they do not change Astur, its build, or its configuration.

## Run

Use an interactive Windows 11 desktop. The Rust runner builds a standalone crate with the `stable-x86_64-pc-windows-gnu` Rust toolchain. The UI Automation locator uses English taskbar labels for some targets.

```powershell
# Read the band and hit-test state of the actual Astur strip. No injected input.
.\tools\taskbar-lift\Watch-TaskbarBand.ps1 -Seconds 30

# Watch a magenta test strip while you use Start. No injected input.
.\tools\taskbar-lift\Run-LiftLab.ps1 -Mode none -Fast -Seconds 60

# Experimental recovery. You open and close Start; the lab may click and change focus.
.\tools\taskbar-lift\Run-LiftLab.ps1 -Mode click-self -Fast -Seconds 60

# Driven control. Replace 400,400 with a safe physical-pixel point inside an
# ordinary app window on the primary monitor. The reset can click this point.
.\tools\taskbar-lift\Run-LiftLab.ps1 -Mode none -Fast -Drive EmptyTaskbar,StartButton,Esc -AppWin 400,400
```

The lab shows a click-through notice and writes local logs to `%TEMP%\lift-lab`. It samples pixels from its own strip and reports `ON-TOP`, `GHOST`, or `hidden`. The notice does not make the *strip* click-through. Avoid the magenta patch when choosing where to click. `-Fast` reasserts the strip as soon as the lab sees the band drop instead of waiting for the next 250 ms timer tick.

Driven runs locate taskbar targets through UI Automation. Use `-Drive GroupPreview,RightClick,TrayOverflow,Clock -SampleMs 7000` to reproduce the popup cases. Open at least two windows of the same app for `GroupPreview`; `RightClick` targets empty taskbar space. `-Repeat` repeats the sequence. Keep hands off the mouse and keyboard during driven runs. Run `Test-StartLift.ps1 -LocateOnly` to inspect the located targets without injecting input.

`Test-StartLift.ps1 -AppPoint x,y` is the earlier control probe. It samples the actual Astur strips and writes logs and screenshots to `%TEMP%\astur-start-lift`. Its optional `-QuitAstur -AsturExe <path>` explicitly quits and restarts Astur. The Rust lab never does that. Review local logs and screenshots before sharing them; they can contain app names, screen coordinates, or desktop content.

## What Explorer does

- On the test setup, the primary `Shell_TrayWnd` moved from desktop band 1 to band 6 when Start opened. It disappeared from `EnumWindows` while lifted. The secondary taskbar stayed in band 1.
- A desktop-band `HWND_TOPMOST` strip still draws below band 6. The taskbar's translucency makes the strip look like a ghost, and clicks reach the taskbar. Explorer can also remain above the strip just after returning to band 1. Comparing the pixels with the band distinguishes the two cases.
- The lingering lift reproduced with Astur quit. Simply hiding the strip while lifted avoided the ghost but left the strip missing for as long as Explorer held the band. It was reverted.
- On the original setup, driven Esc usually dropped the lift by itself. With fast restacking, the test strip returned about 30–75 ms after Start closed instead of the roughly 90–270 ms seen with the 250 ms timer in those Esc runs. In a real Esc trial, Explorer was still lifted after 150 ms. Driven and manual results are not interchangeable.
- Locate buttons before testing. A stale coordinate once hit empty space and looked like a stuck Start-button close. Driven controls also need to reset the band between cases.

## Experiments

| Mode or approach | Result on the test setup |
|---|---|
| `none` | Empty-taskbar closes could stay lifted past the 5 s sample. Real taskbar clicks were more likely to linger than driven clicks. |
| `esc` | Intercepting the taskbar click and sending Esc recovered the strip in about 60 ms, but also ate app-button and tray clicks. |
| `self`, `tray-self` | Foreground changes alone did not lower Explorer. It could refuse focus hand-back and leave the taskbar in front. |
| `wint`, `late-esc`, `tray-esc` | Win+T or Esc after Start closes did not reliably lower Explorer. Some sequences left focus on the taskbar. |
| `click-self` | Activating the taskbar, clicking a tiny lab window, then restoring the app could lower the band. The early version could miss the target or leave the band lifted, and could dismiss shell popups. |
| Reparenting or restacking above Explorer | An owned topmost popup stayed in band 1; creating a child of Explorer's taskbar failed with access denied. Band placement APIs are restricted. |

`click-self` now waits for a held mouse button to release and lets shell popups settle before trying recovery. The injected move and click run in one batch. The lab waits briefly for its own window to activate before moving the cursor back, tries to restore the app, and caps retries at three. This is diagnostic code, not a production fix. It moves the cursor and switches focus; the shell-window and input-timing checks are heuristics.

| Shell UI | What the probes observed |
|---|---|
| App-group thumbnails | `explorer/XamlExplorerHostIslandWindow` took focus but was not found by the visible top-level popup scan. In driven tests Esc did not dismiss it; clicking elsewhere did. |
| Tray overflow | `explorer/TopLevelWindowForOverflowXamlIsland` appeared in the popup scan. In a driven run the strip returned about 0.4 s after dismissal. |
| Clock/calendar | `ShellExperienceHost/Windows.UI.Core.CoreWindow` took focus. Driven Esc dismissed it and brought Start back, so the lab deferred recovery. |
| Taskbar right-click | A driven right-click on empty space closed Start without showing a menu. Right-clicking an app group in a manual run opened a jump list; the lab waited. |

In the final manual run on the original lab, the log recorded 11 Start-close transitions. Ten ran recovery and reached band 1 after one or two synthetic clicks. The other returned to Start during the overflow sequence and deferred to the next close. The jump list and overflow were left open while detected. This does not establish that all shell popups can be detected or that focus restoration always works.

## Still open: Quick Settings

Opening network or sound controls raises the taskbar without Start. The manual trace showed `ShellHost/ControlCenterWindow` followed by `Shell_TrayWnd` still in band 6 after dismissal. The lab never scheduled recovery because it only reacts to Start closing. The band dropped when an app took focus later.

A next experiment would track the raised band and the shell surface that owns it, then consider recovery only after that surface and any popup have closed. That trigger has not been implemented or tested here.
