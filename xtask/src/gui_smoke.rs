//! `cargo run -p xtask -- gui-smoke` - scripted checks against a real window.
//!
//! Builds and launches `examples/smoke` (a fixed-geometry page), drives it
//! with real mouse / keyboard input (`SendInput`, `SetCursorPos`), and
//! checks the outcome from outside the process. Then `examples/windows`
//! (ADR-0214): a note window opened from script, the main window's close
//! refused by the unsaved note, a modal window disabling its owner, and
//! closing the main window ending the process. What it checks:
//!
//! * events the page reports on stdout (`SMOKE change b`, `SMOKE click btn`);
//! * window state: the tooltip and `<select>` popup windows appear (by class
//!   name), custom-chrome maximize / restore (`IsZoomed`), and the close
//!   button ends the process with exit code 0;
//! * UI Automation (ADR-0201): the button is found by its name and role, as
//!   a screen reader finds it, and invoked.
//!
//! Screenshots of the interesting moments go to `target/gui-smoke/*.bmp`
//! for a human to glance at. Live-window input is inherently timing- and
//! focus-sensitive (a window that isn't foreground doesn't get the keys);
//! every wait has a timeout and a failing step says which one it was. Run
//! it on an idle desktop, without touching the mouse.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, ClientToScreen, CreateCompatibleBitmap,
    CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, GetPixel,
    ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
    MOUSEINPUT, SendInput, VIRTUAL_KEY, VK_DOWN, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, FindWindowW, GetClassNameW, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, HWND_TOPMOST, IsWindowVisible,
    IsZoomed, PostMessageW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SetCursorPos,
    SetForegroundWindow, SetWindowPos, WM_CLOSE, WindowFromPoint,
};
use windows::core::{BOOL, PCWSTR};

mod caption_theme;
mod drag_drop;

// The page's geometry contract - keep in sync with `examples/smoke`.
const TITLE_H: f32 = 36.0;
const CAPTION_BTN_W: f32 = 46.0;
/// centres of the page elements, DIPs from the client area's top-left
const TIP: (f32, f32) = (20.0 + 70.0, TITLE_H + 20.0 + 15.0);
const SELECT: (f32, f32) = (20.0 + 80.0, TITLE_H + 80.0 + 10.0);
const BUTTON: (f32, f32) = (20.0 + 60.0, TITLE_H + 140.0 + 15.0);
/// somewhere on the page with nothing under it
const EMPTY: (f32, f32) = (400.0, TITLE_H + 250.0);

const MAIN_CLASS: &str = "rwg_window_class";
const TOOLTIP_CLASS: &str = "rwg_tooltip_class";
const POPUP_CLASS: &str = "rwg_select_popup_class";

pub fn run(root: &Path) -> i32 {
    // A focused repeat still uses the same process and native assertions.
    let filter = std::env::var("RWG_GUI_SMOKE_FILTER").ok();
    // physical pixels everywhere, like the app itself
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let shots = root.join("target").join("gui-smoke");
    let _ = std::fs::create_dir_all(&shots);
    let mut failures = 0;
    let mut executed = 0;
    for (package, exe, steps) in [
        (
            "rwg-example-smoke",
            "smoke",
            Session::steps as fn(&mut Session),
        ),
        ("rwg-example-fps", "fps both vsync 24 1", |s| {
            s.fps_steps("Vsync")
        }),
        ("rwg-example-fps", "fps both uncapped 24 1", |s| {
            s.fps_steps("Uncapped")
        }),
        ("rwg-example-windows", "windows", Session::windows_steps),
        (
            "rwg-example-dialog",
            "dialog --fast-native-dialogs",
            Session::fast_dialog_steps,
        ),
        ("rwg-example-drag-drop", "drag-drop", Session::drop_steps),
        (
            "rwg-example-drag-drop",
            "drag-drop --feature-off",
            Session::drop_disabled_steps,
        ),
        (
            "rwg-example-split-button",
            "split-button",
            Session::split_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-sidebar",
            Session::sidebar_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-controls",
            Session::caption_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-theme",
            Session::caption_theme_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-theme --system-light",
            Session::caption_theme_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-theme --system-dark",
            Session::caption_theme_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-theme --initial-light",
            Session::caption_theme_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-theme --initial-dark",
            Session::caption_theme_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-theme --modal-only --initial-dark",
            Session::caption_theme_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-theme --modal-only --system-light",
            Session::caption_theme_steps,
        ),
        (
            "rwg-example-titlebar",
            "titlebar-theme --modal-only --system-dark",
            Session::caption_theme_steps,
        ),
    ] {
        if filter.as_ref().is_some_and(|filter| !exe.contains(filter)) {
            continue;
        }
        executed += 1;
        println!("building examples/{exe} ...");
        let mut build = Command::new("cargo");
        build.args(["build", "-q", "-p", package]);
        if package == "rwg-example-fps" {
            build.args(["--features", "vsync"]);
        }
        if exe.ends_with(" --feature-off") {
            build.arg("--no-default-features");
        }
        let ok = build.current_dir(root).status().is_ok_and(|s| s.success());
        if !ok {
            eprintln!("gui-smoke: build failed");
            return 1;
        }
        let mut args = exe.split_ascii_whitespace();
        let binary = args.next().expect("example executable");
        let mut child = match Command::new(root.join(format!("target/debug/{binary}.exe")))
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => c,
            Err(e) => {
                eprintln!("gui-smoke: launch failed: {e}");
                return 1;
            }
        };
        let lines = output_lines(&mut child);
        let mut s = Session {
            child,
            lines,
            hwnd: HWND::default(),
            shots: shots.clone(),
            failures: 0,
        };
        steps(&mut s);
        failures += s.failures;
        if s.child.try_wait().ok().flatten().is_none() {
            let _ = s.child.kill();
        }
    }
    if executed == 0 {
        eprintln!("gui-smoke: no scenario matches RWG_GUI_SMOKE_FILTER");
        return 1;
    }
    println!(
        "\ngui-smoke: {}",
        if failures == 0 {
            "all steps passed".to_string()
        } else {
            format!("{failures} step(s) FAILED")
        }
    );
    println!("screenshots: {}", shots.display());
    i32::from(failures > 0)
}

/// Forward the child's output, including JS console diagnostics, and echo it.
fn output_lines(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = channel();
    let streams: [Box<dyn std::io::Read + Send>; 2] = [
        Box::new(child.stdout.take().expect("piped stdout")),
        Box::new(child.stderr.take().expect("piped stderr")),
    ];
    for out in streams {
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                println!("    | {line}");
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
    }
    rx
}

struct Session {
    child: Child,
    lines: Receiver<String>,
    hwnd: HWND,
    shots: PathBuf,
    failures: u32,
}

impl Session {
    fn fps_steps(&mut self, pacing: &str) {
        for driver in ["Native", "JS"] {
            let begin = format!(r#"{{"driver":"{driver}","pacing":"{pacing}""#);
            let end = Instant::now() + Duration::from_secs(12);
            let mut ok = false;
            while let Some(left) = end.checked_duration_since(Instant::now()) {
                let Ok(line) = self.lines.recv_timeout(left) else {
                    break;
                };
                if line.starts_with(&begin) {
                    ok = line
                        .split_once(r#""max_fps_1s":"#)
                        .and_then(|(_, tail)| tail.split(',').next()?.parse::<f64>().ok())
                        .is_some_and(|fps| fps.is_finite() && fps > 0.);
                    break;
                }
            }
            if !self.check(&format!("{driver} completed a full sampling window"), ok) {
                return;
            }
        }
        let exited = poll(5, || self.child.try_wait().ok().flatten());
        self.check(
            "FPS test closed its window",
            exited.is_some_and(|code| code.success()),
        );
    }

    /// Real composited hover and client geometry; snapshots alone miss the punch.
    fn caption_steps(&mut self) {
        println!("  - system caption controls and maximize/restore");
        let Some(hwnd) = poll(10, || main_window(self.child.id())) else {
            self.check("caption-controls window appears", false);
            return;
        };
        self.hwnd = hwnd;
        self.foreground(hwnd);
        let result = (|| -> Result<(), String> {
            use windows::Win32::UI::WindowsAndMessaging::{SW_MAXIMIZE, SW_RESTORE, ShowWindow};
            for (state, command) in [
                ("normal", SW_RESTORE),
                ("maximized", SW_MAXIMIZE),
                ("restored", SW_RESTORE),
            ] {
                unsafe {
                    let _ = ShowWindow(hwnd, command);
                }
                std::thread::sleep(Duration::from_millis(400));
                let bounds = unsafe {
                    uia_by_id(hwnd, "caption-action")?
                        .CurrentBoundingRectangle()
                        .map_err(|e| e.to_string())?
                };
                let origin = self.to_screen((0.0, 0.0));
                let action = (
                    (bounds.left - origin.x) as f32 / self.scale(),
                    (bounds.top - origin.y) as f32 / self.scale(),
                );
                let sample = (
                    action.0 + 3.0,
                    action.1 + (bounds.bottom - bounds.top) as f32 / self.scale() / 2.0,
                );
                if !self.hover((80.0, 120.0)) {
                    return Err("test window is occluded".into());
                }
                std::thread::sleep(Duration::from_millis(100));
                let idle = self.pixel(sample);
                if !self.hover(sample) {
                    return Err("caption action is occluded".into());
                }
                std::thread::sleep(Duration::from_millis(200));
                let hovered = self.pixel(sample);
                if idle
                    .0
                    .abs_diff(hovered.0)
                    .max(idle.1.abs_diff(hovered.1))
                    .max(idle.2.abs_diff(hovered.2))
                    < 12
                {
                    return Err(format!(
                        "{state}: native hover missing: {idle:?} -> {hovered:?}"
                    ));
                }
                self.check(
                    &format!("{state}: caption foreground hover survives native composition"),
                    true,
                );
                let mut native = RECT::default();
                unsafe {
                    windows::Win32::Graphics::Dwm::DwmGetWindowAttribute(
                        hwnd,
                        windows::Win32::Graphics::Dwm::DWMWA_CAPTION_BUTTON_BOUNDS,
                        &mut native as *mut RECT as *mut _,
                        std::mem::size_of::<RECT>() as u32,
                    )
                    .map_err(|e| e.to_string())?;
                }
                let mut window = RECT::default();
                unsafe {
                    GetWindowRect(hwnd, &mut window).map_err(|e| e.to_string())?;
                }
                if bounds.top < 0 || bounds.right > window.left + native.left + 1 {
                    return Err(format!(
                        "{state}: caption action clipped or overlaps native buttons: {bounds:?}"
                    ));
                }
                self.check(
                    &format!("{state}: action stays visible and clear of native buttons"),
                    true,
                );
                self.shot(&format!("40-caption-{state}"));
            }
            self.native_caption_click(1)?;
            if poll(3, || unsafe { IsZoomed(hwnd) }.as_bool().then_some(())).is_none() {
                return Err("native maximize click failed".into());
            }
            self.native_caption_click(1)?;
            if poll(3, || (!unsafe { IsZoomed(hwnd) }.as_bool()).then_some(())).is_none() {
                return Err("native restore click failed while maximized".into());
            }
            self.check("native maximize and restore clicks keep working", true);
            unsafe {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
            }
            std::thread::sleep(Duration::from_millis(300));
            self.native_caption_click(2)?;
            if poll(3, || {
                unsafe { windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd) }
                    .as_bool()
                    .then_some(())
            })
            .is_none()
            {
                return Err("native minimize click failed while maximized".into());
            }
            self.check("native minimize click works while maximized", true);
            unsafe {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
            }
            self.foreground(hwnd);
            std::thread::sleep(Duration::from_millis(300));
            self.native_caption_click(0)?;
            if poll(5, || self.child.try_wait().ok().flatten()).is_none() {
                return Err("native close click failed while maximized".into());
            }
            self.check("native close click works while maximized", true);
            Ok(())
        })();
        if let Err(error) = result {
            self.check(&format!("caption controls: {error}"), false);
        }
        post_close(hwnd);
        let code = poll(5, || self.child.try_wait().ok().flatten());
        self.check(
            "caption-controls window closes normally",
            code.is_some_and(|c| c.success()),
        );
    }

    fn native_caption_click(&self, index: i32) -> Result<(), String> {
        use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_BUTTON_BOUNDS, DwmGetWindowAttribute};
        let mut native = RECT::default();
        let mut window = RECT::default();
        // SAFETY: test-owned HWND and live output rectangles.
        unsafe {
            DwmGetWindowAttribute(
                self.hwnd,
                DWMWA_CAPTION_BUTTON_BOUNDS,
                &mut native as *mut RECT as *mut _,
                std::mem::size_of::<RECT>() as u32,
            )
            .map_err(|e| e.to_string())?;
            GetWindowRect(self.hwnd, &mut window).map_err(|e| e.to_string())?;
        }
        let action = unsafe {
            uia_by_id(self.hwnd, "caption-action")?
                .CurrentBoundingRectangle()
                .map_err(|e| e.to_string())?
        };
        let origin = self.to_screen((0.0, 0.0));
        let x = window.left + native.right - (native.right - native.left) * (2 * index + 1) / 6;
        let y = (action.top + window.top + native.bottom) / 2;
        self.click_at((
            (x - origin.x) as f32 / self.scale(),
            (y - origin.y) as f32 / self.scale(),
        ));
        Ok(())
    }

    /// Native popup focus, both UIA patterns, preserved editors and dismissal.
    fn split_steps(&mut self) {
        println!("  - SplitButton menus and editable popup (UI Automation)");
        let Some(hwnd) = poll(10, || main_window(self.child.id())) else {
            self.check("SplitButton window appears", false);
            return;
        };
        self.hwnd = hwnd;
        self.foreground(hwnd);
        let result = (|| -> Result<(), String> {
            use windows::Win32::UI::Accessibility::{
                IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
                IUIAutomationValuePattern, UIA_ExpandCollapsePatternId, UIA_InvokePatternId,
                UIA_SplitButtonControlTypeId, UIA_ValuePatternId,
            };
            let button = uia_by_id(hwnd, "save")?;
            unsafe {
                if button.CurrentControlType().map_err(|e| e.to_string())?
                    != UIA_SplitButtonControlTypeId
                {
                    return Err("Save must be a UIA SplitButton".into());
                }
                let invoke: IUIAutomationInvokePattern = button
                    .GetCurrentPatternAs(UIA_InvokePatternId)
                    .map_err(|e| e.to_string())?;
                invoke.Invoke().map_err(|e| e.to_string())?;
            }
            if !self.wait_line("SPLIT primary save", 4) {
                return Err("Invoke did not perform the primary action".into());
            }
            self.check(
                "SplitButton exposes Invoke and performs its main action",
                true,
            );
            unsafe {
                let disabled = uia_by_id(hwnd, "disabled")?;
                if disabled.CurrentControlType().map_err(|e| e.to_string())?
                    != UIA_SplitButtonControlTypeId
                    || disabled
                        .CurrentIsEnabled()
                        .map_err(|e| e.to_string())?
                        .as_bool()
                {
                    return Err("disabled SplitButton lost its identity/state".into());
                }
                let invoke: IUIAutomationInvokePattern = disabled
                    .GetCurrentPatternAs(UIA_InvokePatternId)
                    .map_err(|e| e.to_string())?;
                let expand: IUIAutomationExpandCollapsePattern = disabled
                    .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                    .map_err(|e| e.to_string())?;
                if invoke.Invoke().is_ok() || expand.Expand().is_ok() {
                    return Err("disabled SplitButton accepted a native action".into());
                }
            }
            self.check(
                "disabled SplitButton retains both patterns and refuses actions",
                true,
            );
            let expand = |id: &str| -> Result<(), String> {
                let element = uia_by_id(hwnd, id)?;
                unsafe {
                    let p: IUIAutomationExpandCollapsePattern = element
                        .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                        .map_err(|e| e.to_string())?;
                    p.Expand().map_err(|e| e.to_string())
                }
            };
            // Pointer opening must not focus the first command. Hover and
            // keys then share one current row without activating the primary.
            let origin = self.to_screen((0.0, 0.0));
            let scale = self.scale();
            let anchor = unsafe {
                button
                    .CurrentBoundingRectangle()
                    .map_err(|e| e.to_string())?
            };
            self.click_at((
                (anchor.right - 5 - origin.x) as f32 / scale,
                ((anchor.top + anchor.bottom) / 2 - origin.y) as f32 / scale,
            ));
            if !self.wait_line("SPLIT opened save-menu", 4) {
                return Err("pointer did not open the menu".into());
            }
            let popup = poll(4, || window_by_class(self.child.id(), "rwg_popup_class"))
                .ok_or("no pointer-opened popup")?;
            unsafe {
                if uia_by_id(popup, "save-as")?
                    .CurrentHasKeyboardFocus()
                    .map_err(|e| e.to_string())?
                    .as_bool()
                {
                    return Err("pointer opening focused the first command".into());
                }
                let rect = uia_by_id(popup, "dynamic")?
                    .CurrentBoundingRectangle()
                    .map_err(|e| e.to_string())?;
                if !self.hover((
                    ((rect.left + rect.right) / 2 - origin.x) as f32 / scale,
                    ((rect.top + rect.bottom) / 2 - origin.y) as f32 / scale,
                )) {
                    return Err("cannot hover the popup's dynamic command".into());
                }
            }
            self.shot("32-split-pointer-current");
            key(
                self.child.id(),
                windows::Win32::UI::Input::KeyboardAndMouse::VK_HOME,
            );
            if poll(4, || unsafe {
                uia_by_id(popup, "save-as")
                    .ok()?
                    .CurrentHasKeyboardFocus()
                    .ok()?
                    .as_bool()
                    .then_some(())
            })
            .is_none()
            {
                return Err("Home did not move from pointer hover to the first command".into());
            }
            key(
                self.child.id(),
                windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN,
            );
            if !self.wait_line("SPLIT direct save-as", 4)
                || !self.wait_line("SPLIT closed save-menu", 4)
            {
                return Err("keyboard did not activate the current popup command".into());
            }
            self.check(
                "pointer opening leaves focus; hover and keys share one command",
                true,
            );
            expand("save")?;
            if !self.wait_line("SPLIT opened save-menu", 4) {
                return Err("Expand did not open the menu".into());
            }
            let popup = poll(4, || window_by_class(self.child.id(), "rwg_popup_class"))
                .ok_or("no native popup")?;
            self.check("Expand opens a native popup", true);
            std::thread::sleep(Duration::from_millis(250));
            // The cursor is still over Dynamic from pointer opening. Showing
            // a new window below it must not undo keyboard initialization.
            unsafe {
                if !uia_by_id(popup, "save-as")?
                    .CurrentHasKeyboardFocus()
                    .map_err(|e| e.to_string())?
                    .as_bool()
                {
                    return Err("stationary pointer stole keyboard focus on reopening".into());
                }
            }
            self.check("keyboard reopening ignores the stationary pointer", true);
            self.shot("30-split-menu");
            unsafe {
                let rect = uia_by_id(popup, "dynamic")?
                    .CurrentBoundingRectangle()
                    .map_err(|e| e.to_string())?;
                if !self.hover((
                    ((rect.left + rect.right) / 2 - origin.x + 2) as f32 / scale,
                    ((rect.top + rect.bottom) / 2 - origin.y) as f32 / scale,
                )) {
                    return Err("cannot move over the reopened menu".into());
                }
                if uia_by_id(popup, "save-as")?
                    .CurrentHasKeyboardFocus()
                    .map_err(|e| e.to_string())?
                    .as_bool()
                {
                    return Err("first real movement did not release keyboard focus".into());
                }
            }
            self.check("first real move takes over from keyboard opening", true);
            let item = uia_by_id(popup, "save-as")?;
            unsafe {
                let invoke: IUIAutomationInvokePattern = item
                    .GetCurrentPatternAs(UIA_InvokePatternId)
                    .map_err(|e| e.to_string())?;
                invoke.Invoke().map_err(|e| e.to_string())?;
            }
            if !self.wait_line("SPLIT direct save-as", 4)
                || !self.wait_line("SPLIT closed save-menu", 4)
            {
                return Err("delegated click did not close the original menu".into());
            }
            self.check("delegated item click closes the menu", true);
            expand("save")?;
            if !self.wait_line("SPLIT opened save-menu", 4) {
                return Err("menu did not reopen".into());
            }
            let popup = poll(4, || window_by_class(self.child.id(), "rwg_popup_class"))
                .ok_or("no reopened popup")?;
            unsafe {
                let invoke: IUIAutomationInvokePattern = uia_by_id(popup, "dynamic")?
                    .GetCurrentPatternAs(UIA_InvokePatternId)
                    .map_err(|e| e.to_string())?;
                invoke.Invoke().map_err(|e| e.to_string())?;
            }
            if !self.wait_line("SPLIT command dynamic", 4)
                || !self.wait_line("SPLIT closed save-menu", 4)
            {
                return Err("dynamic command did not execute and close".into());
            }
            self.check("beforepopup enables the item; command executes", true);
            expand("settings")?;
            if !self.wait_line("SPLIT opened settings-popup", 4) {
                return Err("editable popup did not open".into());
            }
            let popup = poll(4, || window_by_class(self.child.id(), "rwg_popup_class"))
                .ok_or("no editable popup")?;
            std::thread::sleep(Duration::from_millis(250));
            self.shot("31-split-editable");
            popup_frame_check(popup, uia_by_id(popup, "settings-popup")?)?;
            self.check(
                "editable popup has one surface-aligned CSS frame and native shadow",
                true,
            );
            unsafe {
                let input = uia_by_id(popup, "name")?;
                if !input
                    .CurrentHasKeyboardFocus()
                    .map_err(|e| e.to_string())?
                    .as_bool()
                {
                    return Err("autofocus input has no keyboard focus".into());
                }
                let value: IUIAutomationValuePattern = input
                    .GetCurrentPatternAs(UIA_ValuePatternId)
                    .map_err(|e| e.to_string())?;
                value
                    .SetValue(&windows::core::BSTR::from("Edited through UIA"))
                    .map_err(|e| e.to_string())?;
            }
            self.nested_popup_steps(popup)?;
            unsafe {
                let close: IUIAutomationInvokePattern = uia_by_id(popup, "close-panel")?
                    .GetCurrentPatternAs(UIA_InvokePatternId)
                    .map_err(|e| e.to_string())?;
                close.Invoke().map_err(|e| e.to_string())?;
            }
            if !self.wait_line("SPLIT closed settings-popup", 4) {
                return Err("closest(:popup).closePopup failed".into());
            }
            expand("settings")?;
            if !self.wait_line("SPLIT opened settings-popup", 4) {
                return Err("editable popup did not reopen".into());
            }
            let popup = poll(4, || window_by_class(self.child.id(), "rwg_popup_class"))
                .ok_or("no reopened editable popup")?;
            unsafe {
                let value: IUIAutomationValuePattern = uia_by_id(popup, "name")?
                    .GetCurrentPatternAs(UIA_ValuePatternId)
                    .map_err(|e| e.to_string())?;
                if value.CurrentValue().map_err(|e| e.to_string())? != "Edited through UIA" {
                    return Err("editor state was lost on reopen".into());
                }
                let invoke: IUIAutomationInvokePattern = uia_by_id(popup, "apply")?
                    .GetCurrentPatternAs(UIA_InvokePatternId)
                    .map_err(|e| e.to_string())?;
                invoke.Invoke().map_err(|e| e.to_string())?;
            }
            if !self.wait_line("SPLIT apply Edited through UIA", 4)
                || !self.wait_line("SPLIT closed settings-popup", 4)
            {
                return Err("editable popup command did not preserve its value".into());
            }
            self.check(
                "popup autofocus, editing, closest close and retained value",
                true,
            );
            expand("rtl")?;
            if !self.wait_line("SPLIT opened rtl-menu", 4) {
                return Err("RTL menu did not open".into());
            }
            let popup = poll(4, || window_by_class(self.child.id(), "rwg_popup_class"))
                .ok_or("no RTL popup")?;
            unsafe {
                let anchor = uia_by_id(hwnd, "rtl")?
                    .CurrentBoundingRectangle()
                    .map_err(|e| e.to_string())?;
                let mut rect = RECT::default();
                GetWindowRect(popup, &mut rect).map_err(|e| e.to_string())?;
                if (anchor.right - rect.right).abs() > 2 {
                    return Err("RTL popup is not right aligned".into());
                }
                PostMessageW(
                    Some(popup),
                    windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN,
                    WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 as usize),
                    LPARAM(0),
                )
                .map_err(|e| e.to_string())?;
            }
            if !self.wait_line("SPLIT closed rtl-menu", 4) {
                return Err("Esc did not dismiss the native popup".into());
            }
            self.check("RTL placement and native keyboard Escape", true);
            expand("settings")?;
            if !self.wait_line("SPLIT opened settings-popup", 4) {
                return Err("popup did not open before maximize".into());
            }
            let panel = poll(4, || window_by_class(self.child.id(), "rwg_popup_class"))
                .ok_or("no panel before cascading dismissal")?;
            unsafe {
                let advanced: IUIAutomationExpandCollapsePattern = uia_by_id(panel, "advanced")?
                    .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                    .map_err(|e| e.to_string())?;
                advanced.Expand().map_err(|e| e.to_string())?;
            }
            if !self.wait_line("SPLIT opened advanced-popup", 4) {
                return Err("child did not open before maximize".into());
            }
            unsafe {
                use windows::Win32::UI::WindowsAndMessaging::{
                    SW_MAXIMIZE, SW_RESTORE, ShowWindow,
                };
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            if !self.wait_line("SPLIT closed advanced-popup", 4)
                || !self.wait_line("SPLIT closed settings-popup", 4)
                || window_by_class(self.child.id(), "rwg_popup_class").is_some()
            {
                return Err("maximize/restore left a stale popup".into());
            }
            self.check(
                "maximize/restore dismisses children before parents permanently",
                true,
            );
            Ok(())
        })();
        if let Err(error) = &result {
            eprintln!("  SplitButton: {error}");
        }
        self.check("SplitButton native scenario", result.is_ok());
        post_close(hwnd);
        let code = poll(6, || self.child.try_wait().ok().flatten());
        self.check(
            "SplitButton closes with exit code 0",
            code.is_some_and(|c| c.success()),
        );
    }

    fn nested_popup_steps(&mut self, parent: HWND) -> Result<(), String> {
        use windows::Win32::UI::Accessibility::{
            IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
            IUIAutomationSelectionItemPattern, IUIAutomationValuePattern,
            UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_SelectionItemPatternId,
            UIA_ValuePatternId,
        };
        let expand = |id: &str| -> Result<(), String> {
            unsafe {
                let pattern: IUIAutomationExpandCollapsePattern = uia_by_id(parent, id)?
                    .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                    .map_err(|e| e.to_string())?;
                pattern.Expand().map_err(|e| e.to_string())
            }
        };
        expand("format")?;
        if !self.wait_line("SPLIT opened format", 4) {
            return Err("nested select did not open".into());
        }
        let picker = poll(4, || window_by_class(self.child.id(), POPUP_CLASS))
            .ok_or("no nested select window")?;
        unsafe {
            if !IsWindowVisible(parent).as_bool() {
                return Err("select closed its parent panel".into());
            }
            if uia_by_name(picker, "PDF")?
                .CurrentIsEnabled()
                .map_err(|e| e.to_string())?
                .as_bool()
            {
                return Err("disabled group option is enabled in UIA".into());
            }
            uia_by_name(picker, "Text formats")?;
            let markdown: IUIAutomationSelectionItemPattern = uia_by_name(picker, "Markdown")?
                .GetCurrentPatternAs(UIA_SelectionItemPatternId)
                .map_err(|e| e.to_string())?;
            markdown.Select().map_err(|e| e.to_string())?;
        }
        if !self.wait_line("SPLIT format markdown", 4) || !self.wait_line("SPLIT closed format", 4)
        {
            return Err("grouped label selection did not return the explicit value".into());
        }
        self.check(
            "nested select keeps parent; labels, groups and disabled UIA state",
            true,
        );
        expand("format")?;
        if !self.wait_line("SPLIT opened format", 4) {
            return Err("nested select did not reopen".into());
        }
        let picker = poll(4, || window_by_class(self.child.id(), POPUP_CLASS))
            .ok_or("no reopened nested select window")?;
        std::thread::sleep(Duration::from_millis(250));
        screenshot(picker, &self.shots.join("33-nested-select.bmp")).map_err(|e| e.to_string())?;
        unsafe {
            PostMessageW(
                Some(parent),
                windows::Win32::UI::WindowsAndMessaging::WM_KEYDOWN,
                WPARAM(windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE.0 as usize),
                LPARAM(0),
            )
            .map_err(|e| e.to_string())?;
        }
        if !self.wait_line("SPLIT closed format", 4)
            || !unsafe { IsWindowVisible(parent).as_bool() }
        {
            return Err("Escape dismissed the select's parent".into());
        }
        self.check("Escape closes only nested select", true);
        expand("advanced")?;
        if !self.wait_line("SPLIT opened advanced-popup", 4) {
            return Err("nested SplitButton did not open".into());
        }
        let child = poll(4, || {
            window_by_class_except(self.child.id(), "rwg_popup_class", parent)
        })
        .ok_or("no child popup window")?;
        if poll(4, || unsafe {
            uia_by_id(child, "advanced-text")
                .ok()?
                .CurrentHasKeyboardFocus()
                .ok()?
                .as_bool()
                .then_some(())
        })
        .is_none()
        {
            return Err("child popup editor has no focus".into());
        }
        screenshot(child, &self.shots.join("34-nested-panel.bmp")).map_err(|e| e.to_string())?;
        unsafe {
            if !IsWindowVisible(parent).as_bool() {
                return Err("child popup closed its parent".into());
            }
            let value: IUIAutomationValuePattern = uia_by_id(parent, "name")?
                .GetCurrentPatternAs(UIA_ValuePatternId)
                .map_err(|e| e.to_string())?;
            if value.CurrentValue().map_err(|e| e.to_string())? != "Edited through UIA" {
                return Err("parent editor value changed during child opening".into());
            }
            let close: IUIAutomationInvokePattern = uia_by_id(child, "close-advanced")?
                .GetCurrentPatternAs(UIA_InvokePatternId)
                .map_err(|e| e.to_string())?;
            close.Invoke().map_err(|e| e.to_string())?;
        }
        if !self.wait_line("SPLIT closed advanced-popup", 4) {
            return Err("child closePopup did not close".into());
        }
        if poll(4, || unsafe {
            uia_by_id(parent, "advanced")
                .ok()?
                .CurrentHasKeyboardFocus()
                .ok()?
                .as_bool()
                .then_some(())
        })
        .is_none()
        {
            return Err("child close did not restore focus to its parent opener".into());
        }
        self.check(
            "child panel preserves parent editor and restores opener focus",
            true,
        );
        Ok(())
    }

    fn steps(&mut self) {
        if !self.check("app reports ready", self.wait_line("SMOKE ready", 30)) {
            return;
        }
        let Some(hwnd) = poll(10, || main_window(self.child.id())) else {
            self.check("main window appears", false);
            return;
        };
        self.hwnd = hwnd;
        self.check("main window appears", true);
        self.foreground(hwnd);
        std::thread::sleep(Duration::from_millis(500));
        self.shot("01-start");

        // tooltip after hovering a `title=` element
        self.hover(TIP);
        let tip = poll(4, || visible_window(TOOLTIP_CLASS));
        self.shot("02-tooltip");
        self.check("hover shows the tooltip window", tip.is_some());
        if let Some(tip) = tip {
            let frame =
                uia_by_name(tip, "Smoke tip").and_then(|element| popup_frame_check(tip, element));
            self.check(
                "tooltip frame fills its native surface and retains shadow",
                frame.is_ok(),
            );
            if let Err(error) = frame {
                eprintln!("tooltip frame: {error}");
            }
        }
        self.hover(EMPTY);

        // <select>: click opens the popup window; Down + Enter picks the next row
        self.click_at(SELECT);
        let popup = poll(4, || visible_window(POPUP_CLASS));
        self.shot("03-select-popup");
        self.check("clicking the select opens its popup", popup.is_some());
        if popup.is_some() {
            let lifecycle = self.wait_line("SMOKE popup beforepopup", 4)
                && self.wait_line("SMOKE popup popupopened", 4);
            self.check(
                "select lifecycle prepares then acknowledges native opening",
                lifecycle,
            );
            let expanded = uia_select_expanded(hwnd).unwrap_or(false);
            self.check("UI Automation reports the select expanded", expanded);
            key(self.child.id(), VK_DOWN);
            key(self.child.id(), VK_RETURN);
            let picked = self.wait_line("SMOKE change b", 4);
            self.check("Down + Enter picks the next option (change b)", picked);
            let closed = poll(3, || visible_window(POPUP_CLASS).is_none().then_some(()));
            self.check("the popup closes after the pick", closed.is_some());
            let notified = self.wait_line("SMOKE popup popupclosed", 4);
            self.check("select notifies native closure", notified);
        }

        // A real right click reaches both typed handlers with DIP coordinates,
        // without invoking the button's left-click action.
        self.shot("03-before-right-click");
        if self.hover(BUTTON) {
            mouse(MOUSEEVENTF_RIGHTDOWN);
            let down = self.wait_line("SMOKE right mousedown 80 191 clicks=0", 4);
            mouse(MOUSEEVENTF_RIGHTUP);
            let up = self.wait_line("SMOKE right mouseup 80 191 clicks=0", 4);
            let clicked = self.wait_line("SMOKE click btn", 1);
            self.check(
                "right down/up reach the page without a click",
                down && up && !clicked,
            );
        } else {
            self.check("right down/up reach the page without a click", false);
        }

        // a plain button click
        self.click_at(BUTTON);
        let clicked = self.wait_line("SMOKE click btn", 4);
        self.check("button click reaches its listener", clicked);

        // the same button through UI Automation, as a screen reader drives it
        let invoked = uia_invoke_button(self.hwnd, "Press");
        if let Err(e) = &invoked {
            println!("    ({e})");
        }
        let clicked = invoked.is_ok() && self.wait_line("SMOKE click btn", 4);
        self.check("UI Automation finds the button and invokes it", clicked);
        // its access key, with Windows' Alt+, and its shortcut as the page
        // wrote it (ADR-0226)
        let keys = invoked.unwrap_or_default();
        let want = ("Alt+P".to_string(), "Alt+P".to_string());
        if keys != want {
            println!("    (AccessKey, AcceleratorKey) = {keys:?}");
        }
        self.check(
            "UI Automation reads the button's access key and shortcut",
            keys == want,
        );

        // the <select> again, UI Automation reading its popup as a screen
        // reader does: a pick removes the popup's view in the frame its
        // tree is asked for - that aborted the process once
        self.click_at(SELECT);
        let popup = poll(4, || visible_window(POPUP_CLASS));
        let rows = popup.map(uia_count);
        if let Some(Err(e)) = &rows {
            println!("    ({e})");
        }
        self.check(
            "UI Automation reads the open popup's rows",
            matches!(rows, Some(Ok(n)) if n >= 3),
        );
        if popup.is_some() {
            key(self.child.id(), VK_UP);
            key(self.child.id(), VK_RETURN);
        }
        let picked = self.wait_line("SMOKE change a", 4);
        // the abort came after the change reached the page: give it time
        std::thread::sleep(Duration::from_millis(600));
        let alive = self.child.try_wait().ok().flatten().is_none();
        self.check(
            "a pick while UI Automation listens (change a, still running)",
            picked && alive,
        );

        let closed = self.wait_line("SMOKE popup popupclosed", 4);
        let toggled = (|| -> Result<bool, String> {
            use windows::Win32::UI::Accessibility::{
                IUIAutomationExpandCollapsePattern, UIA_ExpandCollapsePatternId,
            };
            let select = uia_by_id(hwnd, "sel")?;
            unsafe {
                let pattern: IUIAutomationExpandCollapsePattern = select
                    .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
                    .map_err(|e| e.to_string())?;
                pattern.Expand().map_err(|e| e.to_string())?;
                if !self.wait_line("SMOKE popup beforepopup", 4)
                    || !self.wait_line("SMOKE popup popupopened", 4)
                {
                    return Ok(false);
                }
                // UIA actions and native lifecycle callbacks precede the
                // deferred accessibility update; wait for that update too.
                if poll(4, || uia_select_expanded(hwnd).ok().filter(|&v| v)).is_none() {
                    return Ok(false);
                }
                pattern.Collapse().map_err(|e| e.to_string())?;
            }
            Ok(self.wait_line("SMOKE popup popupclosed", 4)
                && poll(4, || uia_select_expanded(hwnd).ok().filter(|&v| !v)).is_some())
        })();
        if let Err(error) = &toggled {
            println!("    ({error})");
        }
        self.check(
            "UI Automation expands and collapses select with lifecycle notifications",
            closed && matches!(toggled, Ok(true)),
        );

        // custom chrome: maximize, restore, close
        self.click_at(self.caption_button(1));
        let max = poll(4, || unsafe { IsZoomed(self.hwnd) }.as_bool().then_some(()));
        std::thread::sleep(Duration::from_millis(300));
        self.shot("04-maximized");
        self.check("caption maximize button maximizes", max.is_some());
        self.click_at(self.caption_button(1));
        let restored = poll(4, || {
            (!unsafe { IsZoomed(self.hwnd) }.as_bool()).then_some(())
        });
        self.check("caption maximize button restores", restored.is_some());

        self.click_at(self.caption_button(0));
        let code = poll(6, || self.child.try_wait().ok().flatten());
        self.check(
            "caption close button exits with code 0",
            code.is_some_and(|c| c.success()),
        );
    }

    /// `examples/windows`: several windows on one loop (ADR-0214), driven
    /// through UI Automation by the buttons' names.
    fn windows_steps(&mut self) {
        println!("  - several windows (examples/windows)");
        if !self.check("app reports ready", self.wait_line("WINDOWS ready", 30)) {
            return;
        }
        let pid = self.child.id();
        let Some(main) = poll(10, || titled_window(pid, "Notes")) else {
            self.check("the main window appears", false);
            return;
        };
        self.hwnd = main;
        self.foreground(main);

        let opened = uia_invoke_button(main, "New note").is_ok()
            && self.wait_line("WINDOWS note opened 1", 4);
        let note = poll(4, || titled_window(pid, "Note 1"));
        self.check(
            "script opens a note in a window of its own",
            opened && note.is_some(),
        );
        let Some(note) = note else { return };
        self.shot("10-note");

        post_close(main);
        let refused = self.wait_line("WINDOWS close refused", 4);
        std::thread::sleep(Duration::from_millis(200));
        let both = unsafe { IsWindowVisible(main).as_bool() && IsWindowVisible(note).as_bool() };
        self.check(
            "closing the main window: the unsaved note refuses, both stay",
            refused && both,
        );

        let saved =
            uia_invoke_button(note, "Save").is_ok() && self.wait_line("WINDOWS saved (empty)", 4);
        self.check("Save in the note reaches the main window", saved);

        let settings = uia_invoke_button(main, "Settings...").is_ok()
            && self.wait_line("WINDOWS settings opened", 4);
        let dialog = poll(4, || titled_window(pid, "Settings"));
        self.shot("11-settings");
        let disabled = !unsafe { IsWindowEnabled(main) }.as_bool();
        self.check(
            "a modal settings window disables its owner",
            settings && dialog.is_some() && disabled,
        );
        if let Some(dialog) = dialog {
            let closed = uia_invoke_button(dialog, "Close").is_ok()
                && self.wait_line("WINDOWS settings closed", 4);
            let enabled = poll(3, || {
                unsafe { IsWindowEnabled(main) }.as_bool().then_some(())
            });
            self.check(
                "closing it enables the owner again",
                closed && enabled.is_some(),
            );
        }

        post_close(main);
        let code = poll(6, || self.child.try_wait().ok().flatten());
        self.check(
            "closing the main window closes the saved note and exits with code 0",
            code.is_some_and(|c| c.success()),
        );
    }

    /// Immediate/worker completion must not destroy a native view while an
    /// outer close/create operation is still on the stack (ADR-0308).
    fn fast_dialog_steps(&mut self) {
        println!("  - fast modal replacement and queued owner destruction");
        if !self.check(
            "fast fixture reports ready",
            self.wait_line("FAST ready", 15),
        ) {
            return;
        }
        let pid = self.child.id();
        let Some(main) = poll(10, || titled_window(pid, "Fast native dialogs")) else {
            self.check("fast fixture window appears", false);
            return;
        };
        self.hwnd = main;
        self.foreground(main);
        for round in 1..=18 {
            let action = match round % 3 {
                0 => "Open inline dialog",
                1 => "Open fast dialog",
                _ => "Open nested dialog",
            };
            let opened = uia_invoke_button(main, action).is_ok();
            let confirm = poll(3, || titled_window(pid, "Fast confirmation"));
            let started =
                confirm.is_some_and(|dialog| uia_invoke_button(dialog, "Continue fast").is_ok());
            let completed = self.wait_line(&format!("FAST completed {round}"), 4);
            let recovered = poll(3, || {
                (unsafe { IsWindowEnabled(main) }.as_bool()
                    && titled_window(pid, "Fast progress").is_none()
                    && titled_window(pid, "Fast nested").is_none()
                    && titled_window(pid, "Fast confirmation").is_none())
                .then_some(())
            });
            if !self.check(
                &format!("fast modal round {round}: {action}, owner recovered, no ghost view"),
                opened && started && completed && recovered.is_some(),
            ) {
                return;
            }
        }
        self.shot("fast-dialogs-completed");
        let closing = uia_invoke_button(main, "Close with queued dialog").is_ok();
        let code = poll(5, || self.child.try_wait().ok().flatten());
        self.check(
            "owner destruction with a queued modal exits normally",
            closing && code.is_some_and(|code| code.success()),
        );
    }

    /// `examples/titlebar`'s sidebar page (ADR-0271): the sidebar's
    /// material shows the window's backdrop, as the title strip above it
    /// does - one surface, not the page's colour - and the window closes.
    fn sidebar_steps(&mut self) {
        println!("  - materials on boxes (examples/titlebar, titlebar-sidebar)");
        let Some(h) = poll(10, || main_window(self.child.id())) else {
            self.check("the window appears", false);
            return;
        };
        self.hwnd = h;
        self.foreground(h);
        // the first frames, and DWM's backdrop behind them
        std::thread::sleep(Duration::from_millis(1500));
        self.shot("20-sidebar");
        // the 52px strip right of its label; the sidebar under its items;
        // the page beside it
        let (strip, side, page) = (
            self.pixel((180.0, 8.0)),
            self.pixel((100.0, 320.0)),
            self.pixel((600.0, 420.0)),
        );
        println!("    strip {strip:?}, sidebar {side:?}, page {page:?}");
        let near = |a: (u8, u8, u8), b: (u8, u8, u8)| {
            a.0.abs_diff(b.0) <= 6 && a.1.abs_diff(b.1) <= 6 && a.2.abs_diff(b.2) <= 6
        };
        self.check(
            "the sidebar shows the title strip's backdrop, one surface",
            near(strip, side),
        );
        post_close(h);
        let code = poll(6, || self.child.try_wait().ok().flatten());
        self.check(
            "closing it exits with code 0",
            code.is_some_and(|c| c.success()),
        );
    }

    /// The colour on screen at a point of the client area (DIP).
    fn pixel(&self, at: (f32, f32)) -> (u8, u8, u8) {
        let p = self.to_screen(at);
        let c = unsafe {
            let dc = GetDC(None);
            let c = GetPixel(dc, p.x, p.y);
            ReleaseDC(None, dc);
            c.0
        };
        (
            (c & 0xff) as u8,
            ((c >> 8) & 0xff) as u8,
            ((c >> 16) & 0xff) as u8,
        )
    }

    fn check(&mut self, what: &str, ok: bool) -> bool {
        println!("{} {what}", if ok { "  PASS" } else { "  FAIL" });
        let _ = std::io::stdout().flush();
        if !ok {
            self.failures += 1;
        }
        ok
    }

    /// Wait for an exact stdout line, skipping others.
    fn wait_line(&self, want: &str, secs: u64) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match self.lines.recv_timeout(left) {
                Ok(l)
                    if l.trim() == want
                        || l.strip_prefix("[rwg/script.console/info] \"")
                            .and_then(|s| s.strip_suffix('"'))
                            == Some(want) =>
                {
                    return true;
                }
                Ok(_) => {}
                Err(_) => return false,
            }
        }
        false
    }

    /// Caption button `i` from the right (0 = close, 1 = maximize, 2 = minimize).
    fn caption_button(&self, i: u32) -> (f32, f32) {
        let w = client_rect(self.hwnd).right as f32 / self.scale();
        (w - CAPTION_BTN_W * (i as f32 + 0.5), TITLE_H / 2.0)
    }

    fn scale(&self) -> f32 {
        unsafe { GetDpiForWindow(self.hwnd) }.max(96) as f32 / 96.0
    }

    fn to_screen(&self, (x, y): (f32, f32)) -> POINT {
        let s = self.scale();
        let mut p = POINT {
            x: (x * s).round() as i32,
            y: (y * s).round() as i32,
        };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut p);
        }
        p
    }

    /// Raise only the window created by this session, avoiding desktop occlusion.
    fn foreground(&self, hwnd: HWND) {
        if !window_belongs_to(hwnd, self.child.id()) {
            return;
        }
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            let _ = SetForegroundWindow(hwnd);
        }
    }

    /// Move only over this process's windows; never drive another app.
    fn hover(&self, at: (f32, f32)) -> bool {
        let p = self.to_screen(at);
        if !window_belongs_to(unsafe { WindowFromPoint(p) }, self.child.id())
            || !window_belongs_to(
                unsafe { WindowFromPoint(POINT { x: p.x - 3, y: p.y }) },
                self.child.id(),
            )
        {
            eprintln!("    input skipped: test window is occluded");
            return false;
        }
        unsafe {
            let _ = SetCursorPos(p.x - 3, p.y);
            std::thread::sleep(Duration::from_millis(60));
            let _ = SetCursorPos(p.x, p.y);
        }
        std::thread::sleep(Duration::from_millis(150));
        true
    }

    fn click_at(&self, at: (f32, f32)) {
        if !self.hover(at) {
            return;
        }
        let mut cursor = POINT::default();
        if unsafe { GetCursorPos(&mut cursor) }.is_err()
            || !window_belongs_to(unsafe { WindowFromPoint(cursor) }, self.child.id())
        {
            eprintln!("    click skipped: pointer left the test process");
            return;
        }
        mouse(MOUSEEVENTF_LEFTDOWN);
        std::thread::sleep(Duration::from_millis(40));
        mouse(MOUSEEVENTF_LEFTUP);
        std::thread::sleep(Duration::from_millis(250));
    }

    fn shot(&self, name: &str) {
        let path = self.shots.join(format!("{name}.bmp"));
        if let Err(e) = screenshot(self.hwnd, &path) {
            println!("    (screenshot {name} failed: {e})");
        }
    }
}

/// Find the button named `name` in `hwnd`'s UI Automation tree and invoke
/// it (ADR-0201).
/// Find the button named `name` through UI Automation and invoke it; its
/// AccessKey and AcceleratorKey.
fn uia_invoke_button(hwnd: HWND, name: &str) -> Result<(String, String), String> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationInvokePattern, TreeScope_Descendants,
        UIA_ButtonControlTypeId, UIA_InvokePatternId, UIA_NamePropertyId,
    };
    use windows::core::BSTR;
    fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
        move |e| format!("{what}: {e}")
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(err("UI Automation"))?;
        let window = uia.ElementFromHandle(hwnd).map_err(err("the window"))?;
        let by_name = uia
            .CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(name)))
            .map_err(err("condition"))?;
        let button = poll(4, || window.FindFirst(TreeScope_Descendants, &by_name).ok())
            .ok_or_else(|| format!("no element named {name:?}"))?;
        let kind = button
            .CurrentControlType()
            .map_err(err("its control type"))?;
        if kind != UIA_ButtonControlTypeId {
            return Err(format!("{name:?} isn't a button"));
        }
        let invoke: IUIAutomationInvokePattern = button
            .GetCurrentPatternAs(UIA_InvokePatternId)
            .map_err(err("its invoke pattern"))?;
        invoke.Invoke().map_err(err("invoke"))?;
        let access = button.CurrentAccessKey().map_err(err("its access key"))?;
        let accel = button
            .CurrentAcceleratorKey()
            .map_err(err("its shortcut"))?;
        Ok((access.to_string(), accel.to_string()))
    }
}

/// How many elements UI Automation finds in `hwnd`'s tree.
fn uia_count(hwnd: HWND) -> Result<i32, String> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants};
    fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
        move |e| format!("{what}: {e}")
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(err("UI Automation"))?;
        let window = uia.ElementFromHandle(hwnd).map_err(err("the popup"))?;
        let all = uia.CreateTrueCondition().map_err(err("condition"))?;
        let found = window
            .FindAll(TreeScope_Descendants, &all)
            .map_err(err("its elements"))?;
        found.Length().map_err(err("their count"))
    }
}

fn uia_select_expanded(hwnd: HWND) -> Result<bool, String> {
    use windows::Win32::UI::Accessibility::{
        ExpandCollapseState_Expanded, IUIAutomationExpandCollapsePattern,
        UIA_ExpandCollapsePatternId,
    };
    let select = uia_by_id(hwnd, "sel")?;
    unsafe {
        let pattern: IUIAutomationExpandCollapsePattern = select
            .GetCurrentPatternAs(UIA_ExpandCollapsePatternId)
            .map_err(|e| e.to_string())?;
        Ok(pattern
            .CurrentExpandCollapseState()
            .map_err(|e| e.to_string())?
            == ExpandCollapseState_Expanded)
    }
}

fn uia_by_id(
    hwnd: HWND,
    id: &str,
) -> Result<windows::Win32::UI::Accessibility::IUIAutomationElement, String> {
    uia_by_property(
        hwnd,
        windows::Win32::UI::Accessibility::UIA_AutomationIdPropertyId,
        id,
    )
}

fn uia_by_name(
    hwnd: HWND,
    name: &str,
) -> Result<windows::Win32::UI::Accessibility::IUIAutomationElement, String> {
    uia_by_property(
        hwnd,
        windows::Win32::UI::Accessibility::UIA_NamePropertyId,
        name,
    )
}

/// Check surface geometry and the native shadow class flag. The visible
/// contour is checked in live screenshots: this DWM border attribute cannot
/// be read back with DwmGetWindowAttribute on the tested Windows build.
fn popup_frame_check(
    hwnd: HWND,
    frame: windows::Win32::UI::Accessibility::IUIAutomationElement,
) -> Result<(), String> {
    use windows::Win32::UI::WindowsAndMessaging::{CS_DROPSHADOW, GCL_STYLE, GetClassLongPtrW};
    let mut bounds = RECT::default();
    // SAFETY: test-owned HWND, live output buffers, initialized UIA interface.
    unsafe {
        if GetClassLongPtrW(hwnd, GCL_STYLE) & CS_DROPSHADOW.0 as usize == 0 {
            return Err("native shadow class flag missing".into());
        }
        GetWindowRect(hwnd, &mut bounds).map_err(|e| e.to_string())?;
        let css = frame
            .CurrentBoundingRectangle()
            .map_err(|e| e.to_string())?;
        // UIA returns an integer RECT: a fractional-DIP f32 endpoint can
        // truncate one physical pixel below its mathematically integral value.
        // Exact frame geometry is checked in the headless regression too.
        if css.left.abs_diff(bounds.left) > 1
            || css.top.abs_diff(bounds.top) > 1
            || css.right.abs_diff(bounds.right) > 1
            || css.bottom.abs_diff(bounds.bottom) > 1
        {
            return Err(format!(
                "CSS frame {css:?} differs from native surface {bounds:?}"
            ));
        }
    }
    Ok(())
}

fn uia_by_property(
    hwnd: HWND,
    property: windows::Win32::UI::Accessibility::UIA_PROPERTY_ID,
    value: &str,
) -> Result<windows::Win32::UI::Accessibility::IUIAutomationElement, String> {
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::System::Variant::VARIANT;
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, TreeScope_Descendants};
    use windows::core::BSTR;
    // Like the other UIA probes, the driver keeps COM initialized for its
    // lifetime: returned pattern/element interfaces remain usable by callers.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| e.to_string())?;
        let window = uia.ElementFromHandle(hwnd).map_err(|e| e.to_string())?;
        let condition = uia
            .CreatePropertyCondition(property, &VARIANT::from(BSTR::from(value)))
            .map_err(|e| e.to_string())?;
        poll(4, || {
            window.FindFirst(TreeScope_Descendants, &condition).ok()
        })
        .ok_or_else(|| format!("no UIA element matching {value}"))
    }
}

/// Call `f` every 50 ms until it returns `Some`, for up to `secs` seconds.
fn poll<T>(secs: u64, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(v) = f() {
            return Some(v);
        }
        if Instant::now() >= end {
            return None;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn w0(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn visible_window(class: &str) -> Option<HWND> {
    let c = w0(class);
    let h = unsafe { FindWindowW(PCWSTR(c.as_ptr()), PCWSTR::null()) }.ok()?;
    unsafe { IsWindowVisible(h) }.as_bool().then_some(h)
}

/// The visible `rwg_window_class` window owned by process `pid`.
fn main_window(pid: u32) -> Option<HWND> {
    window_by_class(pid, MAIN_CLASS)
}

fn window_by_class(pid: u32, class: &str) -> Option<HWND> {
    window_by_class_except(pid, class, HWND::default())
}

fn window_by_class_except(pid: u32, class: &str, except: HWND) -> Option<HWND> {
    struct Find {
        pid: u32,
        class: String,
        found: Option<HWND>,
        except: HWND,
    }
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the `&mut Find` passed to EnumWindows below, alive
        // for the whole (synchronous) enumeration
        let f = unsafe { &mut *(lp.0 as *mut Find) };
        let mut owner = 0u32;
        let mut buf = [0u16; 64];
        // SAFETY: plain queries on a window handle the enumeration handed us,
        // into live local buffers
        let (n, visible) = unsafe {
            GetWindowThreadProcessId(h, Some(&mut owner));
            (GetClassNameW(h, &mut buf), IsWindowVisible(h).as_bool())
        };
        let class = String::from_utf16_lossy(&buf[..n.max(0) as usize]);
        if owner == f.pid && visible && class == f.class && h != f.except {
            f.found = Some(h);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut f = Find {
        pid,
        class: class.into(),
        found: None,
        except,
    };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut Find as isize));
    }
    f.found
}

/// The visible `rwg_window_class` window of process `pid` titled `title`.
fn titled_window(pid: u32, title: &str) -> Option<HWND> {
    struct Find {
        pid: u32,
        title: Vec<u16>,
        found: Option<HWND>,
    }
    unsafe extern "system" fn each(h: HWND, lp: LPARAM) -> BOOL {
        // SAFETY: `lp` is the `&mut Find` passed to EnumWindows below, alive
        // for the whole (synchronous) enumeration
        let f = unsafe { &mut *(lp.0 as *mut Find) };
        let mut owner = 0u32;
        let mut buf = [0u16; 256];
        // SAFETY: plain queries on a window handle the enumeration handed us,
        // into live local buffers
        let (n, visible) = unsafe {
            GetWindowThreadProcessId(h, Some(&mut owner));
            (GetWindowTextW(h, &mut buf), IsWindowVisible(h).as_bool())
        };
        if owner == f.pid && visible && buf[..n.max(0) as usize] == f.title[..] {
            f.found = Some(h);
            return BOOL(0);
        }
        BOOL(1)
    }
    let mut f = Find {
        pid,
        title: title.encode_utf16().collect(),
        found: None,
    };
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut f as *mut Find as isize));
    }
    f.found
}

/// Ask `h` to close, as its close button would.
fn post_close(h: HWND) {
    unsafe {
        let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

fn client_rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    unsafe {
        let _ = GetClientRect(h, &mut r);
    }
    r
}

fn mouse(flags: windows::Win32::UI::Input::KeyboardAndMouse::MOUSE_EVENT_FLAGS) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

fn window_belongs_to(hwnd: HWND, pid: u32) -> bool {
    let mut owner = 0;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut owner));
    }
    owner == pid
}

fn key(pid: u32, vk: VIRTUAL_KEY) {
    if !window_belongs_to(unsafe { GetForegroundWindow() }, pid) {
        eprintln!("    key skipped: foreground belongs to another process");
        return;
    }
    let ev = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    unsafe {
        SendInput(
            &[ev(KEYBD_EVENT_FLAGS(0)), ev(KEYEVENTF_KEYUP)],
            std::mem::size_of::<INPUT>() as i32,
        );
    }
    std::thread::sleep(Duration::from_millis(120));
}

/// Capture the window's on-screen rectangle (whatever is visible there,
/// popups included) as a 32-bit BMP.
fn screenshot(h: HWND, path: &Path) -> std::io::Result<()> {
    let mut r = RECT::default();
    unsafe {
        let _ = GetWindowRect(h, &mut r);
    }
    let (w, ht) = (r.right - r.left, r.bottom - r.top);
    if w <= 0 || ht <= 0 {
        return Err(std::io::Error::other("empty window rect"));
    }
    let mut px = vec![0u8; (w * ht * 4) as usize];
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, ht);
        let old = SelectObject(mem, bmp.into());
        let _ = BitBlt(mem, 0, 0, w, ht, Some(screen), r.left, r.top, SRCCOPY);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -ht, // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        GetDIBits(
            mem,
            bmp,
            0,
            ht as u32,
            Some(px.as_mut_ptr().cast()),
            &mut bi,
            DIB_RGB_COLORS,
        );
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
    }
    // BMP: file header + BITMAPINFOHEADER (top-down, 32 bpp) + pixels
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let data_off = 14 + 40;
    let size = data_off + px.len() as u32;
    f.write_all(b"BM")?;
    f.write_all(&size.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&data_off.to_le_bytes())?;
    f.write_all(&40u32.to_le_bytes())?;
    f.write_all(&w.to_le_bytes())?;
    f.write_all(&(-ht).to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(&[0u8; 24])?; // BI_RGB, sizes, resolution, palette: zero
    f.write_all(&px)?;
    Ok(())
}
