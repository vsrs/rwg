//! `rwg-win` as the host's platform (ADR-0214): it makes the native windows
//! the engine's window table asks for, runs the one message loop, and tells
//! the table when a window is gone.
//!
//! - **Busy windows.** Each window procedure counts itself on the stack
//!   ([`enter`]; a view window counts as its owner, whose state it uses).
//!   [`Platform::with_document`] refuses a window whose count isn't zero -
//!   its state is borrowed up the stack - and otherwise borrows it as the
//!   window procedure does (`win_util`'s contract, ADR-0067). The engine's
//!   queue runs when every count is back to zero.
//! - **Waking.** A hidden window is the host's waker: a finished
//!   resource load or a posted task wakes it, and it posts every window
//!   `WM_APP_RESOURCE_READY`, which pumps that window as before. A window
//!   message survives a nested modal loop (a window being moved or sized),
//!   where a thread message would be lost. It owns the system clipboard too.
//! - **One text measurer** (DirectWrite, its font caches) for every window.

use std::cell::{OnceCell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::rc::Rc;
use std::sync::Once;

use rwg_engine::window::{Platform, PlatformGuard, WindowPlacement, WindowSpec};
use rwg_engine::{Document, Window, WindowError};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, MSG,
    PostMessageW, PostQuitMessage, SW_HIDE, SW_SHOW, SetForegroundWindow, ShowWindow,
    TranslateMessage, WINDOW_EX_STYLE, WM_APP, WM_SETTINGCHANGE, WS_EX_TOOLWINDOW, WS_POPUP,
};
use windows::core::{PCWSTR, Result};

use crate::win_util::{register_class_once, w0};
use crate::window::AppState;

/// Posted to the host's window: something for the windows to pump.
const WM_APP_WAKE: u32 = WM_APP + 3;

/// The text measurer every window shares.
pub(crate) type SharedMeasure = Rc<RefCell<Box<dyn rwg_layout::TextMeasure>>>;

pub(crate) struct WinPlatform {
    /// the host's windows, their native ones, and whether a window has no
    /// frame (custom chrome) - what `placement` needs while the window's
    /// own state is borrowed (asked from its close hook)
    windows: RefCell<HashMap<Window, (HWND, bool)>>,
    /// the host's own window, never shown: the waker's target, the
    /// clipboard's owner, the ear for system settings (ADR-0221)
    message: HWND,
    measure: SharedMeasure,
    #[cfg(feature = "system-drag-drop")]
    _ole: Option<crate::drag_drop::OleApartment>,
}

thread_local! {
    static PLATFORM: OnceCell<Rc<WinPlatform>> = const { OnceCell::new() };
    /// window procedures on the stack, by window (a view's counts as its
    /// owner's)
    static DISPATCH: RefCell<HashMap<isize, Dispatch>> = RefCell::new(HashMap::new());
}

#[derive(Default)]
struct Dispatch {
    depth: u32,
    activations: VecDeque<(HWND, WPARAM, LPARAM)>,
}

/// The platform, made and installed the first time it's asked for.
pub(crate) fn platform() -> Result<Rc<WinPlatform>> {
    if let Some(p) = PLATFORM.with(|p| p.get().cloned()) {
        return Ok(p);
    }
    let p = Rc::new(WinPlatform::new()?);
    PLATFORM.with(|cell| {
        let _ = cell.set(p.clone());
    });
    rwg_engine::window::set_platform(p.clone());
    Ok(p)
}

/// The shared text measurer.
pub(crate) fn measure() -> SharedMeasure {
    match PLATFORM.with(|p| p.get().map(|p| p.measure.clone())) {
        Some(m) => m,
        // a window made outside the platform (none today): its own
        None => Rc::new(RefCell::new(rwg_text::default_engine_with_diagnostics(
            &rwg_engine::host::diagnostics(),
        ))),
    }
}

/// The native window showing `window`, if it's open.
pub(crate) fn hwnd_of(window: Window) -> Option<HWND> {
    PLATFORM.with(|p| {
        p.get()
            .and_then(|p| p.windows.borrow().get(&window).map(|e| e.0))
    })
}

#[cfg(feature = "system-dialogs")]
pub(crate) fn remember(window: Window, hwnd: HWND, frameless: bool) {
    PLATFORM.with(|p| {
        if let Some(p) = p.get() {
            p.windows.borrow_mut().insert(window, (hwnd, frameless));
        }
    });
}

#[cfg(feature = "system-dialogs")]
pub(crate) fn is_frameless(hwnd: HWND) -> bool {
    PLATFORM.with(|p| {
        p.get()
            .is_some_and(|p| p.windows.borrow().values().any(|(h, f)| *h == hwnd && *f))
    })
}

#[cfg(any(feature = "system-dialogs", feature = "system-drag-drop"))]
pub(crate) fn post_host_message(message: u32) -> Result<()> {
    let hwnd = PLATFORM
        .with(|p| p.get().map(|p| p.message))
        .ok_or_else(|| {
            windows::core::Error::from_hresult(windows::core::HRESULT(0x8000FFFFu32 as i32))
        })?;
    // SAFETY: message-only window owned by this UI thread.
    unsafe { PostMessageW(Some(hwnd), message, WPARAM(0), LPARAM(0)) }
}

/// `window`'s native window is gone: off the list.
pub(crate) fn forget(window: Window) {
    PLATFORM.with(|p| {
        if let Some(p) = p.get() {
            let removed = p.windows.borrow_mut().remove(&window);
            #[cfg(feature = "system-dialogs")]
            if let Some((hwnd, _)) = removed {
                crate::system_dialogs::forget(hwnd);
            }
            #[cfg(not(feature = "system-dialogs"))]
            let _ = removed;
        }
    });
}

/// A window procedure of `key`'s window is running: hold this while it does.
pub(crate) struct Busy {
    key: isize,
    _host: PlatformGuard,
}

pub(crate) fn enter(key: HWND) -> Busy {
    let key = key.0 as isize;
    DISPATCH.with(|d| d.borrow_mut().entry(key).or_default().depth += 1);
    Busy {
        key,
        _host: rwg_engine::window::platform_enter(),
    }
}

impl Busy {
    /// OLE can dispatch WM_ACTIVATE while a script is inside IDataObject::GetData.
    /// Do not even borrow AppState then. Keep the notification outside the
    /// document, in order with activation changes on its other windows.
    pub(crate) fn defer_activation(&self, hwnd: HWND, wp: WPARAM, lp: LPARAM) -> bool {
        DISPATCH.with(|d| {
            let mut d = d.borrow_mut();
            let dispatch = d.get_mut(&self.key).unwrap();
            if dispatch.depth == 1 {
                return false;
            }
            dispatch.activations.push_back((hwnd, wp, lp));
            true
        })
    }

    pub(crate) fn destroyed(&self, hwnd: HWND) {
        DISPATCH.with(|d| {
            let mut d = d.borrow_mut();
            let dispatch = d.get_mut(&self.key).unwrap();
            if hwnd.0 as isize == self.key {
                dispatch.activations.clear();
            } else {
                dispatch.activations.retain(|a| a.0 != hwnd);
            }
        });
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        // Keep the outer guard during delivery. New activations join the
        // tail, and the engine's queue runs only after we release the guard.
        while let Some((hwnd, wp, lp)) = DISPATCH.with(|d| {
            let mut d = d.borrow_mut();
            let dispatch = d.get_mut(&self.key)?;
            if dispatch.depth == 1
                && let Some(next) = dispatch.activations.pop_front()
            {
                return Some(next);
            }
            dispatch.depth -= 1;
            if dispatch.depth == 0 {
                d.remove(&self.key);
            }
            None
        }) {
            // SAFETY: WM_DESTROY discards queued targets. No TLS or window
            // borrow survives into the call. Only notify the document here,
            // since Windows already handled the original WM_ACTIVATE.
            unsafe {
                windows::Win32::UI::WindowsAndMessaging::SendMessageW(
                    hwnd,
                    crate::window::WM_APP_ACTIVATION,
                    Some(wp),
                    Some(lp),
                );
            }
        }
    }
}

pub(crate) fn busy(hwnd: HWND) -> bool {
    DISPATCH.with(|d| d.borrow().contains_key(&(hwnd.0 as isize)))
}

impl WinPlatform {
    fn new() -> Result<Self> {
        #[cfg(feature = "system-drag-drop")]
        let ole = match crate::drag_drop::OleApartment::new() {
            Ok(ole) => Some(ole),
            Err(e) => {
                rwg_engine::host::diagnostics().emit(rwg_engine::Diagnostic::new(
                    rwg_engine::DiagnosticLevel::Error,
                    "win.drop",
                    format!("OLE drop receiving unavailable: {e}"),
                ));
                None
            }
        };
        static CLASS: Once = Once::new();
        register_class_once(
            &CLASS,
            "rwg_host_class",
            Default::default(),
            Some(message_wndproc),
        );
        let class = w0("rwg_host_class");
        // A top-level window that's never shown, not a message-only one:
        // only top-level windows hear broadcasts (`WM_SETTINGCHANGE`,
        // ADR-0221). A tool window, unowned: never in the taskbar or Alt+Tab.
        // SAFETY: a window of a registered class; the strings outlive the
        // call
        let message = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                None,
                None,
            )?
        };
        // a worker wakes the loop: the message window's handle crosses as a
        // plain number; `PostMessageW` is fine from any thread
        let raw = message.0 as isize;
        rwg_engine::host::set_waker(move || {
            // SAFETY: posting to a handle that is the message window, or
            // stale after it (the call then fails)
            unsafe {
                let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        });
        // copy / cut / paste reach the system clipboard (ADR-0081), for
        // every document (ADR-0213)
        rwg_engine::host::set_clipboard(rwg_clipboard::system(Some(raw)));
        Ok(WinPlatform {
            #[cfg(feature = "system-drag-drop")]
            _ole: ole,
            windows: RefCell::new(HashMap::new()),
            message,
            measure: Rc::new(RefCell::new(rwg_text::default_engine_with_diagnostics(
                &rwg_engine::host::diagnostics(),
            ))),
        })
    }
}

impl Platform for WinPlatform {
    #[cfg(feature = "system-dialogs")]
    fn file_dialog(
        &self,
        owner: Window,
        kind: rwg_engine::system_dialogs::FileDialogKind,
        options: &rwg_engine::system_dialogs::FileDialogOptions,
    ) -> rwg_engine::system_dialogs::FileDialogResult {
        crate::system_dialogs::synchronous(owner, kind, options)
    }
    #[cfg(feature = "system-dialogs")]
    fn file_dialog_async(
        &self,
        owner: Window,
        kind: rwg_engine::system_dialogs::FileDialogKind,
        options: rwg_engine::system_dialogs::FileDialogOptions,
        done: rwg_engine::system_dialogs::FileDialogCompletion,
    ) {
        crate::system_dialogs::asynchronous(owner, kind, options, done);
    }
    #[cfg(feature = "system-dialogs")]
    fn cancel_file_dialog(&self, owner: Window) {
        crate::system_dialogs::cancel(owner);
    }
    fn prepare(&self, document: &mut Document) {
        crate::window::prepare(document);
    }

    fn open(
        &self,
        window: Window,
        mut document: Document,
        spec: &WindowSpec,
    ) -> std::result::Result<(), String> {
        // a window opened before the platform: prepared now, after its load
        crate::window::prepare(&mut document);
        let owner = spec.owner.and_then(hwnd_of);
        match crate::window::create(window, document, spec, owner) {
            Ok((hwnd, frameless)) => {
                self.windows.borrow_mut().insert(window, (hwnd, frameless));
                #[cfg(feature = "system-drag-drop")]
                if self._ole.is_some()
                    && let Err(e) = crate::drag_drop::register(hwnd, window)
                {
                    rwg_engine::host::diagnostics().emit(rwg_engine::Diagnostic::new(
                        rwg_engine::DiagnosticLevel::Error,
                        "win.drop",
                        format!("RegisterDragDrop failed: {e}"),
                    ));
                }
                Ok(())
            }
            Err(e) => Err(e.to_string()),
        }
    }

    fn close(&self, window: Window) {
        let Some(hwnd) = hwnd_of(window) else {
            rwg_engine::window::window_destroyed(window);
            return;
        };
        // SAFETY: no window procedure is on the stack (the engine's queue
        // runs only then); `WM_DESTROY` frees the state
        unsafe {
            crate::window::before_destroy(hwnd);
            let _ = DestroyWindow(hwnd);
        }
    }

    fn show(&self, window: Window, visible: bool) {
        if let Some(hwnd) = hwnd_of(window) {
            // SAFETY: a live window of this thread
            unsafe {
                let _ = ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
            }
        }
    }

    fn focus(&self, window: Window) {
        if let Some(hwnd) = hwnd_of(window) {
            // SAFETY: a live window of this thread
            unsafe {
                let _ = SetForegroundWindow(hwnd);
            }
        }
    }

    fn placement(&self, window: Window) -> Option<WindowPlacement> {
        let (hwnd, frameless) = *self.windows.borrow().get(&window)?;
        // SAFETY: queries on a live window of this thread into local out
        // parameters; none sends a message to it
        unsafe { placement(hwnd, frameless) }
    }

    fn with_document(
        &self,
        window: Window,
        f: &mut dyn FnMut(&mut Document),
    ) -> std::result::Result<(), WindowError> {
        #[cfg(feature = "system-dialogs")]
        if crate::system_dialogs::paused() {
            return Err(WindowError::Busy);
        }
        let hwnd = hwnd_of(window).ok_or(WindowError::Closed)?;
        if busy(hwnd) {
            return Err(WindowError::Busy);
        }
        {
            // counted while `f` runs: a nested ask for it is busy
            let _busy = enter(hwnd);
            // SAFETY: no window procedure of this window is on the stack
            // (its count is zero), so nothing else borrows its state
            let Some(state) = (unsafe { crate::win_util::state_mut::<AppState>(hwnd) }) else {
                return Err(WindowError::Closed);
            };
            f(&mut state.doc);
        }
        // what `f` changed shows at the window's next pump
        // SAFETY: posting to a live window of this thread
        unsafe {
            let _ = PostMessageW(
                Some(hwnd),
                crate::window::WM_APP_RESOURCE_READY,
                WPARAM(0),
                LPARAM(0),
            );
        }
        Ok(())
    }

    fn quit(&self) {
        // SAFETY: plain Win32 call on the UI thread
        unsafe { PostQuitMessage(0) };
    }
}

impl Drop for WinPlatform {
    fn drop(&mut self) {
        // SAFETY: the message window of this thread
        unsafe {
            let _ = DestroyWindow(self.message);
        }
    }
}

/// `hwnd`'s placement: its restored outer rect's corner in screen px, its
/// restored client size in DIP (the outer size less the frame, none when
/// `frameless`), whether it's maximized.
///
/// # Safety
/// `hwnd` is a live window of this thread.
unsafe fn placement(hwnd: HWND, frameless: bool) -> Option<WindowPlacement> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
    use windows::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, GetWindowPlacement, GetWindowRect, IsIconic,
        IsZoomed, WINDOW_STYLE, WINDOWPLACEMENT,
    };
    // SAFETY: per the contract
    unsafe {
        let maximized = IsZoomed(hwnd).as_bool();
        let mut outer = RECT::default();
        if maximized || IsIconic(hwnd).as_bool() {
            // where it would be restored, in work-area coordinates
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..Default::default()
            };
            GetWindowPlacement(hwnd, &mut wp).ok()?;
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &mut mi);
            let (dx, dy) = (
                mi.rcWork.left - mi.rcMonitor.left,
                mi.rcWork.top - mi.rcMonitor.top,
            );
            let r = wp.rcNormalPosition;
            outer = RECT {
                left: r.left + dx,
                top: r.top + dy,
                right: r.right + dx,
                bottom: r.bottom + dy,
            };
        } else {
            GetWindowRect(hwnd, &mut outer).ok()?;
        }
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut frame = RECT::default();
        if !frameless {
            let style = WINDOW_STYLE(GetWindowLongW(hwnd, GWL_STYLE) as u32);
            let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
            let _ = AdjustWindowRectExForDpi(&mut frame, style, false, ex, dpi);
        }
        let scale = dpi as f32 / 96.0;
        let w = (outer.right - outer.left) - (frame.right - frame.left);
        let h = (outer.bottom - outer.top) - (frame.bottom - frame.top);
        Some(WindowPlacement {
            position: (outer.left, outer.top),
            size: rwg_geom::Size::new(w.max(0) as f32 / scale, h.max(0) as f32 / scale),
            maximized,
        })
    }
}

/// The host's window: a wake-up has every window pump; changed system
/// settings reach every window (ADR-0221).
unsafe extern "system" fn message_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    #[cfg(feature = "clipboard-watch")]
    if msg == windows::Win32::UI::WindowsAndMessaging::WM_CLIPBOARDUPDATE {
        rwg_engine::window::clipboard_changed();
        return LRESULT(0);
    }
    #[cfg(feature = "system-drag-drop")]
    if msg == crate::drag_drop::source::RUN {
        crate::drag_drop::source::run();
        return LRESULT(0);
    }
    #[cfg(feature = "system-dialogs")]
    if crate::system_dialogs::dispatch(msg) {
        return LRESULT(0);
    }
    let post_all = |m: u32| {
        let windows: Vec<HWND> = PLATFORM.with(|p| {
            p.get()
                .map(|p| p.windows.borrow().values().map(|e| e.0).collect())
                .unwrap_or_default()
        });
        for w in windows {
            // SAFETY: posting to a window of this thread, live or stale
            unsafe {
                let _ = PostMessageW(Some(w), m, WPARAM(0), LPARAM(0));
            }
        }
    };
    if msg == WM_APP_WAKE {
        post_all(crate::window::WM_APP_RESOURCE_READY);
        #[cfg(feature = "system-dialogs")]
        if !crate::system_dialogs::paused() {
            rwg_engine::window::run_pending();
        }
        return LRESULT(0);
    }
    // read once here, not by every window; applied by each when it changed
    if msg == WM_SETTINGCHANGE && crate::system::refresh() {
        post_all(crate::window::WM_APP_SETTINGS);
    }
    // SAFETY: the system's own handling of the rest
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Run the message loop until the close policy ends it (ADR-0214): the
/// windows opened so far show first. Returns at once when there's no
/// window and the policy wouldn't wait for one.
pub fn run() -> Result<()> {
    if !rwg_engine::window::start_loop() {
        return Ok(());
    }
    let _host = platform()?;
    #[cfg(feature = "clipboard-watch")]
    // SAFETY: the host owns this HWND on the current thread for the entire loop.
    unsafe {
        windows::Win32::System::DataExchange::AddClipboardFormatListener(_host.message)?;
    }
    rwg_engine::window::run_pending();
    let mut msg = MSG::default();
    // SAFETY: the standard loop on the UI thread
    unsafe {
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    #[cfg(feature = "clipboard-watch")]
    // SAFETY: unregister the same live host window before leaving the UI loop.
    unsafe {
        let _ = windows::Win32::System::DataExchange::RemoveClipboardFormatListener(_host.message);
    }
    #[cfg(feature = "system-dialogs")]
    {
        crate::system_dialogs::shutdown();
        rwg_engine::window::run_pending();
    }
    #[cfg(feature = "system-drag-drop")]
    crate::drag_drop::revoke_all();
    Ok(())
}

/// A modal window's owner is enabled again before it goes, so the owner is
/// what activates next.
pub(crate) fn enable(owner: HWND) {
    // SAFETY: a window of this thread; `WM_ENABLE` it sends finds no state
    // of the closing window borrowed
    unsafe {
        let _ = EnableWindow(owner, true);
    }
}

#[test]
#[ignore = "opens a native window on the interactive desktop"]
fn activation_waits_for_the_script_that_triggered_it() {
    use rwg_engine::EventKind;
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WA_ACTIVE, WM_ACTIVATE};

    platform().unwrap();
    let events = Rc::new(RefCell::new(Vec::new()));
    let off = events.clone();
    let on = events.clone();
    let window = Window::builder()
        .title("Nested activation test")
        .html("<p>Test</p>")
        .on_event(EventKind::Deactivate, move |_, _| {
            off.borrow_mut().push(false)
        })
        .on_event(EventKind::Activate, move |_, _| on.borrow_mut().push(true))
        .expose("nestedActivation", |call, _| {
            let hwnd = call.window().and_then(hwnd_of).ok_or("missing window")?;
            // Simulate OLE dispatching activation while GetData is waiting.
            // SAFETY: this test owns the live window on this thread. Neither
            // message carries a pointer or accesses the system clipboard.
            unsafe {
                SendMessageW(hwnd, WM_ACTIVATE, None, None);
                SendMessageW(hwnd, WM_ACTIVATE, Some(WPARAM(WA_ACTIVE as usize)), None);
            }
            Ok(rwg_value::Value::Undefined)
        })
        .open();
    window
        .with_document(|doc| {
            doc.set_window_active(true);
            events.borrow_mut().clear();
            doc.eval_script("nestedActivation()").unwrap();
            assert!(events.borrow().is_empty());
        })
        .unwrap();
    let seen = events.take();
    window.close();
    assert_eq!(seen, [false, true]);
}

#[test]
#[cfg(feature = "clipboard-watch")]
fn clipboard_update_is_queued_even_while_the_document_is_busy() {
    use std::cell::Cell;
    use windows::Win32::UI::WindowsAndMessaging::{SendMessageW, WM_CLIPBOARDUPDATE};

    let host = WinPlatform::new().unwrap();
    let seen = Rc::new(Cell::new(false));
    let called = seen.clone();
    let window = Window::builder()
        .html("<p>Test</p>")
        .on_event(rwg_engine::EventKind::ClipboardChange, move |_, _| {
            called.set(true)
        })
        .open();
    window
        .with_document(|doc| {
            // SAFETY: this test owns the hidden host window on this thread.
            // Simulate the OS notification without reading or writing user data.
            unsafe { SendMessageW(host.message, WM_CLIPBOARDUPDATE, None, None) };
            assert!(!seen.get());
            doc.pump(&mut rwg_engine::CrudeText);
            assert!(seen.get());
        })
        .unwrap();
    window.close();
}
