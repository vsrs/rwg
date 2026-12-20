//! Native caption CSS scheme regressions; the page has no Rust theme bridge.
use super::*;
use windows::Win32::Graphics::Dwm::{
    DWMWA_CAPTION_BUTTON_BOUNDS, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmFlush, DwmGetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, DispatchMessageW, GW_OWNER, GetMessageW, GetWindow, HTCLOSE,
    HTMAXBUTTON, HTMINBUTTON, IsIconic, MSG, PostThreadMessageW, SC_CLOSE, SW_MAXIMIZE, SW_RESTORE,
    SendMessageW, ShowWindow, TranslateMessage, WINDOW_EX_STYLE, WM_CHAR, WM_KEYDOWN, WM_KEYUP,
    WM_NCACTIVATE, WM_NCHITTEST, WM_QUIT, WM_SYSCOMMAND, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};
use windows::core::w;

impl Session {
    pub(super) fn caption_theme_steps(&mut self) {
        let result = self.caption_theme_run();
        if let Err(error) = result {
            self.check(&format!("CSS native caption: {error}"), false);
        }
        post_close(self.hwnd);
        let code = poll(5, || self.child.try_wait().ok().flatten());
        self.check(
            "CSS caption window closes normally",
            code.is_some_and(|c| c.success()),
        );
    }

    fn caption_theme_run(&mut self) -> Result<(), String> {
        self.hwnd = poll(10, || main_window(self.child.id())).ok_or("theme window missing")?;
        let mut title = [0u16; 256];
        // SAFETY: live test-owned window and output title buffer.
        let n = unsafe { GetWindowTextW(self.hwnd, &mut title) } as usize;
        let title = String::from_utf16_lossy(&title[..n]);
        let fixed = if title.contains("system-light") {
            Some(false)
        } else if title.contains("system-dark") {
            Some(true)
        } else {
            None
        };
        self.foreground(self.hwnd);
        let used = self.caption_report("CAPTION_READY ")?;
        if (title.contains("initial-light") && used) || (title.contains("initial-dark") && !used) {
            return Err("initial explicit CSS scheme did not settle".into());
        }
        self.caption_dark_matches(fixed.unwrap_or(used))?;
        self.check(&format!("{title}: initial used scheme reaches DWM"), true);
        if title.contains("modal-only") {
            // Address the test-owned HWND directly; no global keyboard focus.
            unsafe {
                SendMessageW(self.hwnd, WM_CHAR, Some(WPARAM(0x61)), Some(LPARAM(0)));
            }
            self.caption_modal_run(&title, fixed)?;
            return Ok(());
        }
        // Exercise user-edited state, not merely the initial value attribute.
        key(self.child.id(), VIRTUAL_KEY(0x41));
        for (state, command) in [
            ("normal", SW_RESTORE),
            ("maximized", SW_MAXIMIZE),
            ("restored", SW_RESTORE),
        ] {
            // SAFETY: only changes the state of this test-owned window.
            unsafe {
                let _ = ShowWindow(self.hwnd, command);
            }
            self.foreground(self.hwnd);
            std::thread::sleep(Duration::from_millis(300));
            let before = caption_geometry(self.hwnd)?;
            for (scheme, vk) in [
                ("dark", 0x76),
                ("light", 0x75),
                ("dark", 0x76),
                ("auto", 0x77),
            ] {
                key(self.child.id(), VIRTUAL_KEY(vk));
                let used = self.caption_report(&format!("CAPTION_THEME {scheme} "))?;
                if scheme != "auto" && used != (scheme == "dark") {
                    return Err(format!(
                        "{scheme}: page did not settle to its explicit CSS scheme"
                    ));
                }
                self.caption_dark_matches(fixed.unwrap_or(used))?;
                caption_composition_settled()?;
                if main_window(self.child.id()) != Some(self.hwnd)
                    || caption_geometry(self.hwnd)? != before
                {
                    return Err(format!(
                        "{state}/{scheme}: window or caption geometry changed"
                    ));
                }
                self.caption_native_hits()?;
                self.check(
                    &format!(
                        "{title}: {state}/{scheme} keeps DWM theme, focus, value and geometry"
                    ),
                    true,
                );
                if scheme != "auto" {
                    self.shot(&format!(
                        "50-theme-{}-{state}-{scheme}",
                        fixed.map_or("css", |d| if d { "dark" } else { "light" })
                    ));
                }
            }
            // Give another test-owned window activation, without hiding this
            // one. Its caption must remain readable with inactive DWM paint.
            let helper = ActivationWindow::new()?;
            if poll(3, || {
                (unsafe { GetForegroundWindow() } == helper.hwnd).then_some(())
            })
            .is_none()
            {
                return Err("activation helper did not become foreground".into());
            }
            for (scheme, vk) in [("light", 0x75), ("dark", 0x76)] {
                // Deliver the fixture shortcut to our inactive window without
                // stealing desktop focus back from the activation helper.
                unsafe {
                    SendMessageW(self.hwnd, WM_KEYDOWN, Some(WPARAM(vk)), Some(LPARAM(0)));
                    SendMessageW(self.hwnd, WM_KEYUP, Some(WPARAM(vk)), Some(LPARAM(0)));
                }
                let used = self.caption_report(&format!("CAPTION_THEME {scheme} "))?;
                self.caption_dark_matches(fixed.unwrap_or(used))?;
                caption_composition_settled()?;
                if unsafe { GetForegroundWindow() } != helper.hwnd {
                    return Err("theme switch stole activation".into());
                }
                self.shot(&format!(
                    "51-theme-{}-{state}-inactive-{scheme}",
                    fixed.map_or("css", |d| if d { "dark" } else { "light" })
                ));
            }
            drop(helper);
            self.foreground(self.hwnd);
        }
        self.caption_button_click(1)?;
        if poll(3, || unsafe { IsZoomed(self.hwnd) }.as_bool().then_some(())).is_none() {
            return Err("native maximize click failed".into());
        }
        self.caption_button_click(1)?;
        if poll(3, || {
            (!unsafe { IsZoomed(self.hwnd) }.as_bool()).then_some(())
        })
        .is_none()
        {
            return Err("native restore click failed".into());
        }
        self.caption_button_click(2)?;
        if poll(3, || unsafe { IsIconic(self.hwnd) }.as_bool().then_some(())).is_none() {
            return Err("native minimize click failed".into());
        }
        // SAFETY: restore our minimized window before the close hit-test.
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_RESTORE);
        }
        self.foreground(self.hwnd);
        self.caption_button_click(0)?;
        if poll(5, || self.child.try_wait().ok().flatten()).is_none() {
            return Err("native close click failed".into());
        }
        self.check(
            &format!("{title}: native minimize/maximize/restore/close clicks work"),
            true,
        );
        Ok(())
    }

    fn caption_report(&self, prefix: &str) -> Result<bool, String> {
        let end = Instant::now() + Duration::from_secs(5);
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let line = self.lines.recv_timeout(left).map_err(|e| e.to_string())?;
            let line = line
                .trim()
                .strip_prefix("[rwg/script.console/info] \"")
                .and_then(|s| s.strip_suffix('"'))
                .unwrap_or(line.trim());
            if let Some(report) = line.strip_prefix(prefix) {
                let parts: Vec<_> = report.split_ascii_whitespace().collect();
                if prefix.starts_with("CAPTION_THEME") && parts.get(1) != Some(&"1") {
                    return Err("theme switch lost focus or input value".into());
                }
                if prefix.starts_with("CAPTION_THEME") && parts.get(2) != Some(&"1") {
                    return Err("edited input state was not retained".into());
                }
                return match parts.first() {
                    Some(&"1") => Ok(true),
                    Some(&"0") => Ok(false),
                    _ => Err(format!("bad scheme report: {line}")),
                };
            }
            if line.contains("/warn]") || line.contains("/error]") {
                return Err(format!("page diagnostic: {line}"));
            }
        }
        Err(format!("missing report {prefix}"))
    }

    fn caption_modal_run(&mut self, title: &str, fixed: Option<bool>) -> Result<(), String> {
        let pid = self.child.id();
        let mut serial = 0;
        for scheme in ["dark", "light"] {
            let vk = if scheme == "dark" { 0x76 } else { 0x75 };
            caption_shortcut(self.hwnd, vk);
            let used = self.caption_report(&format!("CAPTION_THEME {scheme} "))?;
            let expected = fixed.unwrap_or(used);
            self.caption_dark_matches(expected)?;
            // Reopening with an unchanged owner theme must initialize each
            // new HWND; an owner-wide change cache cannot do that for it.
            for repeat in 0..2 {
                serial += 1;
                let dialog_serial = serial;
                let dialog_title = format!("Caption theme dialog {serial}");
                caption_shortcut(self.hwnd, 0x78);
                let dialog =
                    poll(5, || titled_window(pid, &dialog_title)).ok_or("modal dialog missing")?;
                self.foreground(dialog);
                caption_composition_settled()?;
                self.caption_modal_shot(
                    dialog,
                    &format!("52-modal-{title}-{scheme}-{repeat}-initial"),
                );
                caption_dark_matches(dialog, expected)?;
                // SAFETY: read-only queries of our fixture's live windows.
                if unsafe { IsWindowEnabled(self.hwnd) }.as_bool()
                    || unsafe { GetWindow(dialog, GW_OWNER) }.map_err(|e| e.to_string())?
                        != self.hwnd
                {
                    return Err("modal owner relationship changed".into());
                }
                self.check(
                    &format!(
                        "{title}: {scheme} dialog {repeat} has the current native theme on open"
                    ),
                    true,
                );
                let geometry = caption_geometry(dialog)?;
                unsafe {
                    SendMessageW(dialog, WM_CHAR, Some(WPARAM(0x61)), Some(LPARAM(0)));
                }
                for (name, key_code) in [
                    ("light", 0x75),
                    ("dark", 0x76),
                    ("auto", 0x77),
                    (scheme, vk),
                ] {
                    caption_shortcut(dialog, key_code);
                    let used = self.caption_report(&format!("CAPTION_THEME {name} "))?;
                    caption_dark_matches(dialog, fixed.unwrap_or(used))?;
                    self.caption_dark_matches(fixed.unwrap_or(used))?;
                    if titled_window(pid, &dialog_title) != Some(dialog)
                        || caption_geometry(dialog)? != geometry
                    {
                        return Err("modal theme switch replaced or resized its window".into());
                    }
                }
                // Exercise the standard non-client activation message path.
                unsafe {
                    SendMessageW(dialog, WM_NCACTIVATE, Some(WPARAM(0)), Some(LPARAM(0)));
                }
                caption_dark_matches(dialog, expected)?;
                caption_composition_settled()?;
                self.caption_modal_shot(
                    dialog,
                    &format!("53-modal-{title}-{scheme}-{repeat}-inactive"),
                );
                unsafe {
                    SendMessageW(dialog, WM_NCACTIVATE, Some(WPARAM(1)), Some(LPARAM(0)));
                }
                self.foreground(dialog);
                if repeat == 0 {
                    serial += 1;
                    let nested_title = format!("Caption theme dialog {serial}");
                    caption_shortcut(dialog, 0x78);
                    let nested = poll(5, || titled_window(pid, &nested_title))
                        .ok_or("nested modal missing")?;
                    self.foreground(nested);
                    caption_dark_matches(nested, expected)?;
                    if unsafe { IsWindowEnabled(dialog) }.as_bool()
                        || unsafe { GetWindow(nested, GW_OWNER) }.map_err(|e| e.to_string())?
                            != dialog
                    {
                        return Err("nested modal owner relationship changed".into());
                    }
                    for (name, key_code) in [("light", 0x75), ("dark", 0x76), (scheme, vk)] {
                        caption_shortcut(nested, key_code);
                        let used = self.caption_report(&format!("CAPTION_THEME {name} "))?;
                        caption_dark_matches(nested, fixed.unwrap_or(used))?;
                        caption_dark_matches(dialog, fixed.unwrap_or(used))?;
                    }
                    caption_composition_settled()?;
                    self.caption_modal_shot(nested, &format!("54-modal-{title}-{scheme}-nested"));
                    caption_shortcut(nested, 0x1b);
                    if !self.caption_report(&format!("CAPTION_MODAL_CLOSED {serial} "))? {
                        return Err("nested cancel did not restore focus".into());
                    }
                    if poll(3, || {
                        (titled_window(pid, &nested_title).is_none()
                            && unsafe { IsWindowEnabled(dialog) }.as_bool())
                        .then_some(())
                    })
                    .is_none()
                    {
                        return Err("nested dialog did not release its owner".into());
                    }
                    // The close Promise removes the nested DOM subtree. Make
                    // the surviving dialog pump again, checking its focus and
                    // edited field after that cleanup, not just HWND teardown.
                    caption_shortcut(dialog, vk);
                    self.caption_report(&format!("CAPTION_THEME {scheme} "))?;
                    caption_dark_matches(dialog, expected)?;
                    self.foreground(dialog);
                    caption_composition_settled()?;
                    self.caption_modal_shot(dialog, &format!("55-modal-{title}-{scheme}-resumed"));
                    self.check(
                        &format!("{title}: {scheme} survives dynamic nested dialog removal"),
                        true,
                    );
                }
                // Check the native close hit target, then its native command.
                let at = caption_button(dialog, 0)?;
                let point = ((at.y as u32 & 0xffff) << 16) | (at.x as u32 & 0xffff);
                let hit = unsafe {
                    SendMessageW(
                        dialog,
                        WM_NCHITTEST,
                        Some(WPARAM(0)),
                        Some(LPARAM(point as isize)),
                    )
                };
                if hit.0 != HTCLOSE as isize {
                    return Err("modal lost its native close hit target".into());
                }
                unsafe {
                    SendMessageW(
                        dialog,
                        WM_SYSCOMMAND,
                        Some(WPARAM(SC_CLOSE as usize)),
                        Some(LPARAM(0)),
                    );
                }
                if !self.caption_report(&format!("CAPTION_MODAL_CLOSED {dialog_serial} "))? {
                    return Err("modal close did not cancel and restore focus".into());
                }
                if poll(3, || {
                    (titled_window(pid, &dialog_title).is_none()
                        && unsafe { IsWindowEnabled(self.hwnd) }.as_bool())
                    .then_some(())
                })
                .is_none()
                {
                    return Err("modal dialog did not release its owner".into());
                }
                self.foreground(self.hwnd);
                self.check(&format!("{title}: {scheme} dialog {repeat} keeps state, geometry, theme and native close"), true);
            }
        }
        Ok(())
    }

    fn caption_modal_shot(&mut self, dialog: HWND, name: &str) {
        let old = self.hwnd;
        self.hwnd = dialog;
        self.shot(name);
        self.hwnd = old;
    }

    fn caption_dark_matches(&self, dark: bool) -> Result<(), String> {
        caption_dark_matches(self.hwnd, dark)
    }

    fn caption_native_hits(&self) -> Result<(), String> {
        for (i, expected) in [HTCLOSE, HTMAXBUTTON, HTMINBUTTON].into_iter().enumerate() {
            let p = caption_button(self.hwnd, i)?;
            let point = ((p.y as u32 & 0xffff) << 16) | (p.x as u32 & 0xffff);
            // SAFETY: synchronous read-only hit-test of our own window.
            let hit = unsafe {
                SendMessageW(
                    self.hwnd,
                    WM_NCHITTEST,
                    Some(WPARAM(0)),
                    Some(LPARAM(point as isize)),
                )
            };
            if hit.0 != expected as isize {
                return Err(format!("native button {i}: hit {} != {expected}", hit.0));
            }
        }
        Ok(())
    }

    fn caption_button_click(&self, index: usize) -> Result<(), String> {
        let p = caption_button(self.hwnd, index)?;
        let origin = self.to_screen((0.0, 0.0));
        self.click_at((
            (p.x - origin.x) as f32 / self.scale(),
            (p.y - origin.y) as f32 / self.scale(),
        ));
        Ok(())
    }
}

fn caption_shortcut(hwnd: HWND, vk: usize) {
    // SAFETY: callers pass a fixture-owned HWND found by PID and title.
    unsafe {
        SendMessageW(hwnd, WM_KEYDOWN, Some(WPARAM(vk)), Some(LPARAM(0)));
        SendMessageW(hwnd, WM_KEYUP, Some(WPARAM(vk)), Some(LPARAM(0)));
    }
}

fn caption_dark_matches(hwnd: HWND, dark: bool) -> Result<(), String> {
    if poll(3, || {
        let mut actual = BOOL(0);
        // SAFETY: live test-owned window, BOOL output with its exact byte size.
        let ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &mut actual as *mut _ as *mut _,
                std::mem::size_of::<BOOL>() as u32,
            )
        };
        (ok.is_ok() && actual.as_bool() == dark).then_some(())
    })
    .is_none()
    {
        return Err(format!("DWM did not reach dark={dark}"));
    }
    Ok(())
}

fn caption_composition_settled() -> Result<(), String> {
    // Attribute readback precedes Mica's appearance animation. Judge the
    // composed caption after that animation, not an intermediate colour.
    std::thread::sleep(Duration::from_millis(500));
    // SAFETY: waits for the compositor; no handles or borrowed state.
    unsafe { DwmFlush() }.map_err(|e| e.to_string())
}

fn caption_geometry(hwnd: HWND) -> Result<[i32; 14], String> {
    let (mut window, mut client, mut buttons, mut origin) = (
        RECT::default(),
        RECT::default(),
        RECT::default(),
        POINT::default(),
    );
    // SAFETY: our live HWND, output buffers with their correct sizes.
    unsafe {
        GetWindowRect(hwnd, &mut window).map_err(|e| e.to_string())?;
        GetClientRect(hwnd, &mut client).map_err(|e| e.to_string())?;
        ClientToScreen(hwnd, &mut origin)
            .ok()
            .map_err(|e| e.to_string())?;
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CAPTION_BUTTON_BOUNDS,
            &mut buttons as *mut _ as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok([
        window.left,
        window.top,
        window.right,
        window.bottom,
        client.left,
        client.top,
        client.right,
        client.bottom,
        origin.x,
        origin.y,
        buttons.left,
        buttons.top,
        buttons.right,
        buttons.bottom,
    ])
}

fn caption_button(hwnd: HWND, index: usize) -> Result<POINT, String> {
    let g = caption_geometry(hwnd)?;
    Ok(POINT {
        x: g[0] + g[12] - ((g[12] - g[10]) as f32 / 3.0 * (index as f32 + 0.5)) as i32,
        y: g[1] + (g[11] + g[13]) / 2,
    })
}

/// The driver blocks on fixture output and DWM. Keep the helper's queue
/// responsive during those waits or Windows may activate a ghost window.
struct ActivationWindow {
    hwnd: HWND,
    thread_id: u32,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl ActivationWindow {
    fn new() -> Result<Self, String> {
        let (ready, rx) = channel();
        let worker = std::thread::spawn(move || {
            // SAFETY: the OS STATIC class needs no custom callback. Only
            // this thread dispatches messages and destroys the window.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("Caption activation helper"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE,
                    20,
                    200,
                    280,
                    160,
                    None,
                    None,
                    None,
                    None,
                )
            };
            let hwnd = match hwnd {
                Ok(hwnd) => hwnd,
                Err(e) => {
                    let _ = ready.send(Err(e.to_string()));
                    return;
                }
            };
            // SAFETY: publish the HWND value for identity checks only.
            // The window already exists, so the thread has a message queue.
            unsafe {
                let id = GetWindowThreadProcessId(hwnd, None);
                let _ = SetForegroundWindow(hwnd);
                if ready.send(Ok((hwnd.0 as usize, id))).is_ok() {
                    let mut msg = MSG::default();
                    while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                        let _ = TranslateMessage(&msg);
                        DispatchMessageW(&msg);
                    }
                }
                let _ = DestroyWindow(hwnd);
            }
        });
        let (handle, thread_id) = rx.recv().map_err(|e| e.to_string())??;
        Ok(Self {
            hwnd: HWND(handle as _),
            thread_id,
            worker: Some(worker),
        })
    }
}
impl Drop for ActivationWindow {
    fn drop(&mut self) {
        // SAFETY: stop our helper even on an early assertion failure.
        if let Some(worker) = self.worker.take()
            && unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) }.is_ok()
        {
            let _ = worker.join();
        }
    }
}
