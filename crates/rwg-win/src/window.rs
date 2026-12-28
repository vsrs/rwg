//! Win32 window + message loop: owns a [`rwg_engine::Document`], drives it, and
//! renders it with the Direct2D `render::Renderer`.
//!
//! * **Loop**: a bare `GetMessageW` pump (ADR-0012 - the `Executor` trait isn't
//!   extracted yet, nothing needs timers / async in the slice).
//! * **Input -> events**: `WM_MOUSE*` / `WM_KEY*` translate to
//!   `Document::pointer_* / wheel / key_*`, which fire the DOM events and run
//!   default actions (`:hover` / `:active` / `:focus`, click synthesis, scroll) -
//!   the window keeps no shadow interaction state (ADR-0030). Scrollbar-thumb
//!   drag and track-click stay here as chrome (-> `rwg-behaviors` later,
//!   ADR-0023).
//! * **Paint**: `pump_and_present` invalidates only the engine's damage rect
//!   when it has one and `WM_PAINT` clips the redraw to `rcPaint` (ADR-0028);
//!   full paths (load / resize / DPI) redraw everything. The window class has
//!   no `CS_HREDRAW`/`CS_VREDRAW` - `WM_SIZE` already redraws synchronously, so
//!   those would only force a redundant second full `WM_PAINT` each step.
//! * **DPI**: per-monitor v2; the document viewport is physical size / scale so
//!   the display list is in logical px.
//!
//! * **Text input**: `WM_CHAR` and IMM32 composition go to the document as
//!   text, separate from keys (`ime.rs`, ADR-0083).
//!
//! Not yet: layered windows, a11y, drag-and-drop.

use std::ffi::c_void;

use rwg_engine::Document;
use rwg_engine::window::WindowSpec;
use rwg_geom::{Point, Rect, Size};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::DwmDefWindowProc;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, ClientToScreen, EndPaint, InvalidateRect, PAINTSTRUCT, ScreenToClient,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor,
    GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TME_NONCLIENT,
    TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, HCURSOR,
    HTCLIENT, HWND_TOP, IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_HELP, IDC_IBEAM,
    IDC_NO, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_WAIT, IsZoomed,
    KillTimer, LoadCursorW, NCCALCSIZE_PARAMS, PostMessageW, RegisterClassW, SM_CXFRAME,
    SM_CXPADDEDBORDER, SM_CYFRAME, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SetCursor, SetTimer, SetWindowPos,
    ShowWindow, WA_INACTIVE, WINDOW_EX_STYLE, WM_ACTIVATE, WM_APP, WM_CANCELMODE,
    WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND,
    WM_IME_COMPOSITION, WM_IME_ENDCOMPOSITION, WM_IME_SETCONTEXT, WM_IME_STARTCOMPOSITION,
    WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCCREATE, WM_NCHITTEST, WM_NCLBUTTONDOWN,
    WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_PAINT, WM_SETCURSOR, WM_SIZE, WM_SYSCHAR,
    WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WNDCLASS_STYLES, WNDCLASSW, WS_OVERLAPPEDWINDOW,
    WS_VISIBLE,
};
#[cfg(feature = "a11y")]
use windows::Win32::UI::WindowsAndMessaging::{WM_GETOBJECT, WM_KILLFOCUS, WM_SETFOCUS};
use windows::core::{PCWSTR, Result};

/// `SetTimer` id for the text-caret blink; its period is the focused
/// field's (`Document::caret_blink`, ADR-0144).
const CARET_BLINK_TIMER: usize = crate::timers::CARET_BLINK;

/// `SetTimer` id for animation frames, set while the document animates
/// (ADR-0094) - distinct from the tooltip's, whose `KillTimer` used to
/// stop it (`timers.rs`).
const ANIMATION_TIMER: usize = crate::timers::ANIMATION;
/// Legacy animation frame period (ms), also used after a clock failure.
const ANIMATION_FRAME_MS: u32 = 16;

/// Posted by a resource-loading worker thread (via [`WindowWaker`]) when a
/// load completes, so the blocking `GetMessageW` pump below wakes up and
/// repaints even though no real input event arrived (ADR-0041) - otherwise a
/// `background-image` fetch that finishes between user input would sit
/// invisible until the next mouse move.
pub(crate) const WM_APP_RESOURCE_READY: u32 = WM_APP + 1;

/// Posted by the host's window when the system settings changed
/// (`crate::system`, ADR-0221): the window applies them to its document.
pub(crate) const WM_APP_SETTINGS: u32 = WM_APP + 4;

/// Document delivery only. The original WM_ACTIVATE already ran DefWindowProc.
pub(crate) const WM_APP_ACTIVATION: u32 = WM_APP + 6;

use crate::chrome;
use crate::keyboard;
use crate::render::{Renderer, is_recreate_target};
use crate::win_util::{attach_state, lparam_xy, state_mut, take_state, w0};

mod input;
mod view_window;

/// After this many consecutive failed `Renderer::new` attempts we stop retrying
/// on every paint (the window stays blank) until the next resize / DPI change,
/// which resets the counter. Keeps a genuinely broken device from spinning.
const MAX_RENDERER_RETRIES: u32 = 5;

/// The window's D2D renderer, plus a fallback state for when the device is gone.
enum RendererSlot {
    /// boxed - [`Renderer`] carries a couple of hashmaps, far bigger than the
    /// `Down` variant
    Ready(Box<Renderer>),
    /// needs (re)creation; `retries` failed attempts so far
    Down { retries: u32 },
}

impl RendererSlot {
    fn as_mut(&mut self) -> Option<&mut Renderer> {
        match self {
            RendererSlot::Ready(r) => Some(&mut **r),
            RendererSlot::Down { .. } => None,
        }
    }
    /// Allow retrying `Renderer::new` again (call on resize / DPI change).
    fn arm_retry(&mut self) {
        if let RendererSlot::Down { retries } = self {
            *retries = 0;
        }
    }
}

/// `WM_MOUSELEAVE` - not surfaced by the `windows` crate's WindowsAndMessaging
/// module. Fires once after a `TrackMouseEvent(TME_LEAVE)` request, then the
/// request is consumed (must be re-armed on the next `WM_MOUSEMOVE`).
const WM_MOUSELEAVE: u32 = 0x02A3;

/// The window's outer rect (`x, y, w, h`, physical px) when the page sizes
/// it (ADR-0187): the client size `<html>` asks for, within the work area of
/// the monitor under the cursor, plus the frame (none with custom chrome,
/// whose client is the whole window), centred in that work area. `None`
/// when the page sizes neither axis.
///
/// # Safety
/// Win32 calls on the UI thread with live locals.
unsafe fn initial_rect(
    state: &mut AppState,
    fallback: Size,
    style: windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE,
    custom_chrome: bool,
) -> Option<(i32, i32, i32, i32)> {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
    };
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    // SAFETY: plain Win32 queries with live out-params, on the UI thread
    unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return None;
        }
        let work = mi.rcWork;
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let dpi = dx.max(96);
        let scale = dpi as f32 / 96.0;
        let (ww, wh) = (work.right - work.left, work.bottom - work.top);
        // the frame around a client area at this DPI
        let frame = if custom_chrome {
            RECT::default()
        } else {
            let mut r = RECT::default();
            let _ = AdjustWindowRectExForDpi(&mut r, style, false, WINDOW_EX_STYLE(0), dpi);
            r
        };
        let (fw, fh) = (frame.right - frame.left, frame.bottom - frame.top);
        // the client may take the work area less the frame
        let limits = Size::new(
            (ww - fw).max(1) as f32 / scale,
            (wh - fh).max(1) as f32 / scale,
        );
        let asked = state
            .doc
            .content_size(&mut **state.measure.borrow_mut(), limits);
        if asked.width.is_none() && asked.height.is_none() {
            return None;
        }
        let outer = |dip: Option<f32>, frame: i32, given: f32| match dip {
            Some(v) => (v * scale).round() as i32 + frame,
            None => given as i32,
        };
        let w = outer(asked.width, fw, fallback.w).min(ww);
        let h = outer(asked.height, fh, fallback.h).min(wh);
        Some((work.left + (ww - w) / 2, work.top + (wh - h) / 2, w, h))
    }
}

/// Open one window showing `html`, titled `title` (given to the page as
/// `document.title` would be, ADR-0216), and run the loop until the close
/// policy ends it (ADR-0214): `Window::builder().title(title).html(html)`,
/// then [`run`](crate::run).
pub fn run_window(title: &str, html: &str) -> Result<()> {
    rwg_engine::Window::builder().title(title).html(html).open();
    crate::platform::run()
}

/// What a window's document is told of the system and of this platform
/// before its page loads ([`rwg_engine::window::Platform::prepare`]).
pub(crate) fn prepare(doc: &mut Document) {
    // text comes from `WM_CHAR` / the IME, not from key presses (ADR-0083)
    doc.set_host_text_input(true);
    #[cfg(feature = "vsync")]
    doc.use_frame_clock();
    // a dialog may open in a window of its own (ADR-0188)
    doc.set_window_views(true);
    // what `caret-blink-time: auto` means (ADR-0144); the system's
    // animation effects decide the wheel (ADR-0111) and
    // `prefers-reduced-motion` (ADR-0114) - as the host last read them
    // (ADR-0221)
    let s = crate::system::current();
    doc.set_system_caret_blink(s.caret_blink);
    doc.set_smooth_wheel(s.animates);
    doc.set_reduced_motion(!s.animates);
}

/// What goes before a window is destroyed: a modal window enables its
/// owner again, so the owner is what activates next.
///
/// # Safety
/// No borrow of `hwnd`'s state may be live.
pub(crate) unsafe fn before_destroy(hwnd: HWND) {
    #[cfg(feature = "system-drag-drop")]
    crate::drag_drop::revoke(hwnd);
    // SAFETY: per the contract, nothing else borrows the state
    let owner = unsafe { state_mut::<AppState>(hwnd) }.and_then(|s| s.disables);
    if let Some(owner) = owner {
        crate::platform::enable(owner);
    }
}

/// Make the native window showing `window`'s document
/// ([`rwg_engine::window::Platform::open`]), owned by `owner`, which a
/// modal one disables while it shows.
/// The window and whether it has no frame (custom chrome: the client is the
/// whole window).
pub(crate) fn create(
    window: rwg_engine::Window,
    doc: Document,
    spec: &WindowSpec,
    owner: Option<HWND>,
) -> Result<(HWND, bool)> {
    // SAFETY: Win32 window setup on this (the UI) thread: class registration and creation with
    // strings that outlive the calls; the state pointer handed to CreateWindowExW is a leaked
    // Box<AppState> that wndproc takes ownership of (see `win_util`); every later call uses the
    // live `hwnd`
    unsafe {
        // Per-monitor DPI v2: render at physical resolution instead of letting
        // the DWM bitmap-stretch a 96-DPI surface (which blurs everything on a
        // scaled display). Must run before the first window is created. Ignored
        // if already set by a manifest or on older Windows.
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        let hinstance = GetModuleHandleW(None)?;
        let class_name = w0("rwg_window_class");
        static CLASS: std::sync::Once = std::sync::Once::new();
        CLASS.call_once(|| {
            let wc = WNDCLASSW {
                // No CS_HREDRAW / CS_VREDRAW: `WM_SIZE` already does a full
                // synchronous redraw, so those flags only add a *second* full-area
                // `WM_PAINT` per resize step. Without them the follow-up `WM_PAINT`
                // is just the newly-exposed strip (or nothing on shrink).
                style: WNDCLASS_STYLES(0),
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&wc);
        });

        let mut state = Box::new(AppState {
            doc,
            window,
            disables: if spec.modal { owner } else { None },
            frame_dark: None,
            renderer: RendererSlot::Down { retries: 0 },
            main: input::Input::new(HWND::default(), None, 1.0),
            measure: crate::platform::measure(),
            nc_mouse_tracked: false,
            cursor: rwg_engine::CursorIcon::Default,
            select_popup_placement: spec.select_popup_placement,
            chrome_mode: None,
            last_extend_top: -1,
            backdrop: None,
            whole_frame: false,
            warned_materials: Vec::new(),
            deferred: Default::default(),
            draining_deferred: false,
            engine_capture: None,
            ime: Default::default(),
            animation_timer: None,
            #[cfg(feature = "vsync")]
            clock: crate::frame_clock::Clock::new(spec.frame_pacing),
            caret_timer: None,
            views: Vec::new(),
            #[cfg(feature = "a11y")]
            a11y: None,
        });
        // Markup alone decides (ADR-0058, point 2) - no separate opt-in.
        state.chrome_mode = state.doc.title_chrome_mode();

        // A text-only (or absent) `<title>` sets the OS window text as usual;
        // custom chrome still sets it too (Alt+Tab / taskbar tooltip still
        // want *something*, even though it's not painted in the client area).
        let effective_title = state.doc.take_title_change().unwrap_or_default();
        let title_w = w0(&effective_title);
        let has_chrome = state.chrome_mode.is_some();
        // Captured now, before `state` moves into `lpCreateParams` below -
        // applied right after `CreateWindowExW` returns, from the *caller*,
        // matching the one proven-working reference (`dwm-custom-caption`
        // skill): Mica set from inside `WM_CREATE` itself is untested and
        // not worth risking on a feature that already works this way.
        // the first of the page's materials that is Windows' (ADR-0270)
        let backdrop_material = rwg_engine::choose_material(
            &state.doc.title_materials(),
            "Windows",
            chrome::backdrop_of,
            &state.doc.diagnostics(),
        );
        state.backdrop = backdrop_material;
        // `WS_EX_APPWINDOW | WS_EX_WINDOWEDGE` was tried for `type=system`
        // (matching `examples/dwm-buttons`' own creation style) alongside
        // the Mica-after-`SWP_FRAMECHANGED` reorder below, on the theory
        // that it might also matter for Mica - checked directly (removed,
        // Mica still rendered correctly), so it doesn't: the reorder alone
        // is what fixed it. No ex-style needed for any chrome mode.
        // the page may size the window (ADR-0187): on the monitor under the
        // cursor, where a new window opens
        let mut style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
        // a window over another minimizes and maximizes with it, not alone
        if owner.is_some() {
            use windows::Win32::UI::WindowsAndMessaging::{WS_MAXIMIZEBOX, WS_MINIMIZEBOX};
            style &= !(WS_MINIMIZEBOX | WS_MAXIMIZEBOX);
        }
        let (x, y, w, h) = if spec.size_to_content {
            initial_rect(&mut state, spec.size, style, has_chrome)
        } else {
            None
        }
        .unwrap_or((
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            spec.size.w as i32,
            spec.size.h as i32,
        ));
        // a window with an owner opens centred over it (ADR-0214), within
        // the work area of the owner's monitor
        let (x, y) = match owner {
            Some(o) => {
                use windows::Win32::Graphics::Gdi::{
                    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
                };
                let mut r = RECT::default();
                let _ = windows::Win32::UI::WindowsAndMessaging::GetWindowRect(o, &mut r);
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let _ = GetMonitorInfoW(MonitorFromWindow(o, MONITOR_DEFAULTTONEAREST), &mut mi);
                let work = mi.rcWork;
                let x = r.left + (r.right - r.left - w) / 2;
                let y = r.top + (r.bottom - r.top - h) / 2;
                (
                    x.min(work.right - w).max(work.left),
                    y.min(work.bottom - h).max(work.top),
                )
            }
            None => (x, y),
        };
        // a position saved before (`WindowBuilder::position`), kept within
        // the work area of the monitor nearest it - that monitor may be gone
        let (x, y) = match spec.position {
            Some((px, py)) => {
                use windows::Win32::Graphics::Gdi::{
                    GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
                };
                let mut mi = MONITORINFO {
                    cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                    ..Default::default()
                };
                let mon = MonitorFromPoint(POINT { x: px, y: py }, MONITOR_DEFAULTTONEAREST);
                let _ = GetMonitorInfoW(mon, &mut mi);
                let work = mi.rcWork;
                (
                    px.min(work.right - w).max(work.left),
                    py.min(work.bottom - h).max(work.top),
                )
            }
            None => (x, y),
        };
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            // `WS_VISIBLE` baked into the *creation* style itself, not a
            // later `ShowWindow`/`SetWindowPos(SWP_SHOWWINDOW)` call - found
            // live (ADR-0058 point 9): a backdrop material requested on a
            // window that's still hidden at that point (the previous
            // behavior here) rendered as Windows' own plain flat default
            // instead of the real accent-tinted Mica a `material` attribute
            // asked for, even though the `DwmSetWindowAttribute` call itself
            // reported success - matches `examples/dwm-buttons`' own proven
            // creation order (`dwm-custom-caption` skill), which never
            // shows this symptom.
            style,
            x,
            y,
            w,
            h,
            owner,
            None,
            Some(hinstance.into()),
            Some(Box::into_raw(state) as *const c_void),
        )?;
        // maximized: the rect above is where it restores to. Not
        // `WS_MAXIMIZE` at creation - a top-level window's first show takes
        // the process's `STARTUPINFO` (a launcher's "show normal") over it
        if spec.maximized {
            let _ = ShowWindow(hwnd, SW_MAXIMIZE);
        }
        // a modal window disables its owner while it shows
        if spec.modal
            && let Some(owner) = owner
        {
            let _ = EnableWindow(owner, false);
        }

        if has_chrome {
            // The window is already visible (`WS_VISIBLE` at creation,
            // above) - this is purely "redo the non-client split now that
            // `AppState` is reachable": a new top-level window's *very
            // first* `WM_NCCALCSIZE` always arrives with `wParam = FALSE`
            // (a plain proposed-rect query, not the customizable
            // `NCCALCSIZE_PARAMS` form) regardless of when the window
            // becomes visible or whether `AppState` already exists - a
            // `SWP_FRAMECHANGED` forces the real, customized recalc this
            // needs.
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER,
            );
        }

        // `SWP_FRAMECHANGED` above rebuilds non-client state. Apply the
        // requested backdrop after that rebuild, matching the proven
        // `dwm-buttons` order: a later frame recalculation can otherwise
        // leave DWM's ordinary caption material in place.
        if let Some(material) = backdrop_material
            && let Err(e) = chrome::set_backdrop_material(hwnd, material)
        {
            // `state` moved into `lpCreateParams` above; `WM_NCCREATE`
            // (run synchronously inside `CreateWindowExW`) already
            // stashed the same pointer in `GWLP_USERDATA`, so it's safe
            // to reach through that to log a failure here the same way
            // every other DWM call in this module does.
            if let Some(state) = state_mut::<AppState>(hwnd) {
                state
                    .doc
                    .diagnostics()
                    .emit(rwg_diagnostics::Diagnostic::new(
                        rwg_diagnostics::DiagnosticLevel::Error,
                        "win.chrome",
                        format!("DWMWA_SYSTEMBACKDROP_TYPE failed: {e}"),
                    ));
            }
        }

        Ok((hwnd, has_chrome))
    }
}

pub(crate) struct AppState {
    pub(crate) doc: Document,
    /// the host's handle on this window (ADR-0214)
    pub(crate) window: rwg_engine::Window,
    /// the owner a modal window disables while it shows
    disables: Option<HWND>,
    /// the frame's colour as last set from the page's scheme (`None`:
    /// not yet)
    frame_dark: Option<bool>,
    renderer: RendererSlot,
    /// this window's input state: its handle, DPI, pointer, scrollbar drag,
    /// hover tip (the views' are in [`Self::views`], ADR-0188)
    main: input::Input,
    /// shared by every window ([`crate::platform`])
    measure: crate::platform::SharedMeasure,
    /// as `Input::mouse_tracked`, but the `TME_NONCLIENT` request behind
    /// `WM_NCMOUSELEAVE` (custom-chrome buttons live in the non-client area,
    /// ADR-0058 point 3) - a separate OS-side arm/consume cycle from the
    /// plain client one above.
    nc_mouse_tracked: bool,
    /// cursor shape for the element under the pointer, cached from the last
    /// `pointer_moved`. `WM_SETCURSOR` reads this - it must **not** call into
    /// the engine (that message is `SendMessage`d by the OS and can re-enter
    /// while the doc is already borrowed).
    cursor: rwg_engine::CursorIcon,
    /// where a `<select>`'s dropdown opens (ADR-0057, the window's builder)
    select_popup_placement: rwg_engine::SelectPopupPlacement,
    /// `Some` once `<title>` has real element children (ADR-0058, point 2) -
    /// `None` means an ordinary OS-drawn title bar, untouched by any of this
    /// module's `WM_NCCALCSIZE`/`WM_NCHITTEST`/NC-mouse-bridging code.
    chrome_mode: Option<rwg_engine::TitleChromeMode>,
    /// The `top` px last actually handed to `chrome::extend_frame` (`type=
    /// system` only; `-1` = never applied yet, so the first real call always
    /// goes through). `docs/win-dwm.md`: reapplying the same margin on every
    /// event risks flicker, so this guards `DwmExtendFrameIntoClientArea` to
    /// only fire on a genuine change - either the native button cluster's
    /// own size (DPI change) or the chrome title's laid-out content height
    /// growing past it (ADR-0058 point 8).
    last_extend_top: i32,
    /// the window's backdrop, as set: its `<title material>`, or the first
    /// Windows name a material box gave (ADR-0270, ADR-0271)
    backdrop: Option<windows::Win32::Graphics::Dwm::DWM_SYSTEMBACKDROP_TYPE>,
    /// the frame covers the whole window: the page has material boxes
    /// (ADR-0271)
    whole_frame: bool,
    /// the boxes' name lists already warned about, once each
    warned_materials: Vec<std::sync::Arc<str>>,
    /// Win32 calls that re-enter this window procedure, queued by handlers
    /// and run by `wndproc` once the handler's borrow of this state has
    /// ended (see [`Deferred`]).
    deferred: std::collections::VecDeque<Deferred>,
    /// A native operation may synchronously dispatch more messages. Those
    /// handlers enqueue work but must not drain it until this operation returns.
    draining_deferred: bool,
    /// the window holding Windows' mouse capture for the engine's pointer
    /// capture, if one does (ADR-0262)
    engine_capture: Option<HWND>,
    /// `WM_CHAR` / IME text input (ADR-0083)
    ime: crate::ime::Ime,
    /// [`ANIMATION_TIMER`]'s current period (ms), if set
    animation_timer: Option<u32>,
    #[cfg(feature = "vsync")]
    clock: crate::frame_clock::Clock,
    /// what [`CARET_BLINK_TIMER`] runs for, if it runs (ADR-0144)
    caret_timer: Option<rwg_engine::CaretBlink>,
    /// the windows this one's views show in (ADR-0188)
    views: Vec<view_window::ViewEntry>,
    /// UI Automation (ADR-0201), from `WM_CREATE`
    #[cfg(feature = "a11y")]
    a11y: Option<crate::a11y::A11y>,
}

/// A Win32 call that synchronously sends messages back to this window -
/// re-entering `wndproc`, which borrows [`AppState`] afresh. Made while a
/// handler still holds `&mut AppState` (worse, inside a `&mut self`
/// method), that second borrow would alias the first. Handlers queue these
/// instead; [`run_deferred`] performs them right after the handler, before
/// `wndproc` returns (ADR-0067), re-deriving the state between steps and holding no
/// borrow across the call itself.
enum Deferred {
    /// chrome minimize / maximize / restore (ADR-0058): sends `WM_SIZE`
    ShowWindow(windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD),
    /// `WM_DPICHANGED`'s suggested window rect: sends `WM_SIZE`
    MoveTo(RECT),
    /// `WM_CLOSE` approved: sends `WM_DESTROY`, which frees the state
    Destroy,
    /// the document's title changed (ADR-0216): `SetWindowTextW` sends
    /// `WM_SETTEXT`
    Title(String),
    /// the page's colour scheme turned (ADR-0200): the frames of this
    /// window and its views follow; DWM may repaint the frame at once
    DarkFrame(bool),
    /// IME on / off / placement / completion (ADR-0083): IMM sends
    /// `WM_IME_*` back
    Ime(HWND, crate::ime::ImeOps),
    /// a view's window to open or close (ADR-0188): creating, enabling and
    /// destroying windows send messages to both
    View(rwg_engine::ViewRequest),
    /// take Windows' mouse capture for this window, or let it go
    /// (ADR-0262): both send `WM_CAPTURECHANGED`
    Capture(Option<HWND>),
    /// UI Automation events (ADR-0201): raising them can send
    /// `WM_GETOBJECT`
    #[cfg(feature = "a11y")]
    A11yEvents(rwg_accesskit_windows::QueuedEvents),
}

impl AppState {
    fn pump_and_present(&mut self, hwnd: HWND) {
        let stats = self.doc.pump_timed(&mut **self.measure.borrow_mut());
        // A chrome button was clicked, or a view (a dialog, a `<select>`'s
        // dropdown, ADR-0188 / ADR-0222) opened or closed - regardless of
        // `stats.changed` below, which only gates *this* pump's own
        // repaint. Both are queued (`Deferred`): making a window / resizing
        // one re-enters the window procedure.
        self.poll_pending_chrome_command(hwnd);
        self.poll_view_requests();
        // the window follows the document's title (ADR-0216); a title in a
        // hidden `<title>` may change with nothing to repaint
        if let Some(title) = self.doc.take_title_change() {
            self.deferred.push_back(Deferred::Title(title));
        }
        self.queue_frame_theme();
        self.queue_ime();
        self.sync_animation_timer(hwnd);
        self.sync_caret_timer(hwnd);
        #[cfg(feature = "a11y")]
        {
            if let Some(a) = &mut self.a11y
                && let Some(events) = a.update(&self.doc, self.main.dpi_scale, stats.changed)
            {
                self.deferred.push_back(Deferred::A11yEvents(events));
            }
            // the views' windows' trees (ADR-0211)
            for v in &mut self.views {
                if let Some(events) = v.a11y.update(&self.doc, v.input.dpi_scale, stats.changed) {
                    self.deferred.push_back(Deferred::A11yEvents(events));
                }
            }
        }
        if !stats.changed {
            return;
        }
        if stats.views {
            self.invalidate_views();
        }
        if std::env::var_os("RWG_WIN_DEBUG").is_some() {
            self.doc
                .diagnostics()
                .emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Trace,
                    "win.pump",
                    format!(
                        "pump -> {} (restyle {:?}, layout {:?}, paint {:?})",
                        match stats.damage {
                            Some(d) => format!("incremental, damage {d:?}"),
                            None => "FULL repaint".into(),
                        },
                        stats.restyle,
                        stats.layout,
                        stats.paint,
                    ),
                ));
        }
        // Invalidate only the changed region when the engine gave us one
        // (ADR-0028); `WM_PAINT` reads back the accumulated `rcPaint` and clips
        // the redraw to it. `None` => whole window.
        // SAFETY: plain Win32 call on this window's live handle; no pointers kept past the call
        unsafe {
            match stats.damage {
                Some(d) => {
                    let r = self.damage_to_client_rect(d);
                    let _ = InvalidateRect(Some(hwnd), Some(&r), false);
                }
                None => {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
        }
    }

    /// Where the element `anchor` shows on screen (px), the window it
    /// shows in and that window's scale: what a `<select>`'s dropdown is
    /// placed against (ADR-0222). The window is the one the element shows
    /// in (a view's, ADR-0188), which keeps the keyboard focus.
    pub(super) fn anchor_screen_rect(&self, anchor: rwg_dom::NodeId) -> (HWND, RECT, f32) {
        let window = self.window_of(Some(anchor));
        let (hwnd, s) = (window.hwnd, window.dpi_scale);
        // `box_of` is **document**-space (scroll is a paint-time translate,
        // ADR-0023); `viewport_rect_of` subtracts every enclosing scroll
        // offset back out - page scroll included, unless the `<select>`
        // sits in the pinned custom title strip (ADR-0059) - to land on
        // where the box is actually *drawn* right now.
        let bb = self
            .doc
            .viewport_rect_of(anchor)
            .unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
        let mut top_left = POINT {
            x: (bb.x * s).round() as i32,
            y: (bb.y * s).round() as i32,
        };
        let mut bottom_right = POINT {
            x: (bb.right() * s).round() as i32,
            y: (bb.bottom() * s).round() as i32,
        };
        // SAFETY: plain Win32 call on this window's live handle; no pointers kept past the call;
        // the POINTs are live locals
        unsafe {
            let _ = ClientToScreen(hwnd, &mut top_left);
            let _ = ClientToScreen(hwnd, &mut bottom_right);
        }
        let rect = RECT {
            left: top_left.x,
            top: top_left.y,
            right: bottom_right.x,
            bottom: bottom_right.y,
        };
        (hwnd, rect, s)
    }

    /// A `minimize`/`maximize`/`close` `app-region` element was clicked this
    /// pump (ADR-0058, point 7) - translate it into the one thing `rwg-engine`
    /// itself is never allowed to touch directly, a real `HWND` (ADR-0008).
    /// `Close` goes through `WM_CLOSE` like a real system close button would,
    /// not a direct `DestroyWindow`, so the close hooks (ADR-0214) still get
    /// a say.
    fn poll_pending_chrome_command(&mut self, hwnd: HWND) {
        let Some(cmd) = self.doc.take_pending_chrome_command() else {
            return;
        };
        match cmd {
            rwg_engine::PendingChromeCommand::Minimize => {
                self.deferred.push_back(Deferred::ShowWindow(SW_MINIMIZE));
            }
            rwg_engine::PendingChromeCommand::ToggleMaximize => {
                // SAFETY: plain Win32 call on this window's live handle; no pointers kept past the
                // call
                let cmd = if unsafe { IsZoomed(hwnd) }.as_bool() {
                    SW_RESTORE
                } else {
                    SW_MAXIMIZE
                };
                self.deferred.push_back(Deferred::ShowWindow(cmd));
            }
            // SAFETY: PostMessageW only queues; nothing re-enters
            rwg_engine::PendingChromeCommand::Close => unsafe {
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            },
        }
    }

    /// Engine-DIP damage rect -> physical client `RECT`, inflated 1 px so
    /// antialiased edges on the boundary are fully covered.
    fn damage_to_client_rect(&self, d: Rect) -> RECT {
        let s = self.main.dpi_scale;
        RECT {
            left: ((d.x * s).floor() as i32) - 1,
            top: ((d.y * s).floor() as i32) - 1,
            right: ((d.right() * s).ceil() as i32) + 1,
            bottom: ((d.bottom() * s).ceil() as i32) + 1,
        }
    }

    /// Return the live renderer, (re)creating it if the device was lost. Retries
    /// are capped ([`MAX_RENDERER_RETRIES`]); [`RendererSlot::arm_retry`] resets
    /// the cap on the next resize / DPI change.
    fn ensure_renderer(&mut self, hwnd: HWND) -> Option<&mut Renderer> {
        let prev_retries = match &self.renderer {
            RendererSlot::Ready(_) => None,
            RendererSlot::Down { retries } if *retries < MAX_RENDERER_RETRIES => Some(*retries),
            RendererSlot::Down { .. } => return None,
        };
        if let Some(prev) = prev_retries {
            let vp = self.doc.viewport();
            match Renderer::new(
                hwnd,
                vp,
                self.main.dpi_scale,
                self.doc.diagnostics(),
                #[cfg(feature = "vsync")]
                (self.clock.pacing == rwg_engine::FramePacing::Uncapped),
            ) {
                Ok(r) => self.renderer = RendererSlot::Ready(Box::new(r)),
                Err(e) => {
                    let n = prev + 1;
                    self.renderer = RendererSlot::Down { retries: n };
                    if n == 1 || n == MAX_RENDERER_RETRIES {
                        self.doc.diagnostics().emit(rwg_diagnostics::Diagnostic::new(
                            rwg_diagnostics::DiagnosticLevel::Error,
                            "win.render",
                            format!("renderer (re)create failed (attempt {n}/{MAX_RENDERER_RETRIES}): {e}"),
                        ));
                    }
                    return None;
                }
            }
        }
        self.renderer.as_mut()
    }

    /// Pump + draw a frame right now (no `WM_PAINT` round-trip). Used on resize
    /// so the newly-exposed edges are never shown stale/empty. On a lost device
    /// it drops the renderer and asks for another paint to rebuild it.
    ///
    /// `clip_px` is the invalid region in **physical client px** (`WM_PAINT`'s
    /// `rcPaint`); `None` redraws the whole surface. The retained render target
    /// keeps pixels outside it, so only that region rasterizes.
    /// Run [`CARET_BLINK_TIMER`] at the focused field's blink interval
    /// while it has a blinking caret (ADR-0144). `SetTimer` again restarts
    /// the countdown, so after a key the caret stays on a whole interval.
    fn sync_caret_timer(&mut self, hwnd: HWND) {
        let want = self.doc.caret_blink();
        if want == self.caret_timer {
            return;
        }
        self.caret_timer = want;
        // SAFETY: plain timer calls on this window's live handle
        unsafe {
            match want {
                Some(b) => {
                    let ms = (b.interval.as_millis() as u32).max(1);
                    SetTimer(Some(hwnd), CARET_BLINK_TIMER, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(hwnd), CARET_BLINK_TIMER);
                }
            }
        }
    }

    /// With a display clock the timer serves deadlines only. Defer
    /// scheduling during a display paint until EndPaint has consumed the
    /// current request. Otherwise a new internal paint can get lost.
    fn sync_animation_timer(&mut self, hwnd: HWND) {
        #[cfg(feature = "vsync")]
        if self.clock.painting {
            return;
        }
        #[cfg(feature = "vsync")]
        let continuous = self.clock.sync(hwnd, &self.doc);
        #[cfg(not(feature = "vsync"))]
        let continuous = self.doc.animating();
        let want = if continuous {
            Some(ANIMATION_FRAME_MS)
        } else {
            self.doc
                .next_timer_in()
                .map(|ms| (ms.ceil() as u32).clamp(1, u32::MAX / 2))
        };
        if want == self.animation_timer {
            return;
        }
        self.animation_timer = want;
        // SAFETY: plain timer calls on this window's live handle
        unsafe {
            match want {
                Some(ms) => {
                    SetTimer(Some(hwnd), ANIMATION_TIMER, ms, None);
                }
                None => {
                    let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
                }
            }
        }
    }

    /// After a pump: queue what the IME needs now (ADR-0083) - on / off,
    /// completion, and the caret, which a resize or a scroll can move even
    /// mid-composition.
    /// It's the window the focus shows in that types (a view's, ADR-0188).
    fn queue_ime(&mut self) {
        let window = self.window_of(self.doc.focused());
        let (hwnd, dpi) = (window.hwnd, window.dpi_scale);
        if let Some(ops) = self.ime.plan(&self.doc, dpi, hwnd) {
            self.deferred.push_back(Deferred::Ime(hwnd, ops));
        }
    }

    /// One frame policy for this document's main and dialog windows.
    fn frame_dark_scheme(&self) -> bool {
        let used = self.doc.dark_scheme();
        self.chrome_mode.map_or(used, |m| m.frame_dark_scheme(used))
    }

    /// Queue DWM work after releasing the state borrow, including first paint
    /// and resize pumps. The media preference remains a separate input.
    fn queue_frame_theme(&mut self) {
        let dark = self.frame_dark_scheme();
        if self.frame_dark != Some(dark) {
            self.frame_dark = Some(dark);
            self.deferred.push_back(Deferred::DarkFrame(dark));
        }
    }

    fn render_now(&mut self, hwnd: HWND, clip_px: Option<RECT>) {
        // Tell the engine the native caption cluster's own height *before*
        // this frame's `pump()` lays anything out (ADR-0058 point 8): a
        // chrome title shorter than this floor would otherwise let body
        // content start inside the area `punch` below unconditionally clears
        // every frame, silently erasing its own top few pixels. A no-op call
        // once this has already converged (checked with a 0.01px tolerance
        // inside `set_chrome_min_height`), so doing it every frame costs
        // nothing beyond the DWM query `type=system` already made here
        // regardless.
        let native_min_px = matches!(
            self.chrome_mode,
            Some(rwg_engine::TitleChromeMode::System(_))
        )
        .then(|| {
            let fallback = chrome::system_caption_height(hwnd).unwrap_or(0);
            let metrics = chrome::caption_metrics(hwnd, fallback);
            let m = metrics.height;
            self.doc
                .set_chrome_min_height((m - metrics.top_inset) as f32 / self.main.dpi_scale);
            self.doc
                .set_chrome_top_inset(metrics.top_inset as f32 / self.main.dpi_scale);
            // and the title's content keeps clear of the caption buttons
            // (ADR-0253): from their left edge to the window's right one
            self.doc
                .set_chrome_reserved(0.0, metrics.right as f32 / self.main.dpi_scale);
            m
        });
        if native_min_px.is_none() {
            self.doc.set_chrome_top_inset(0.0);
        }
        // An internal paint has just pumped this frame before BeginPaint.
        // Settle again only for new work such as caption geometry.
        #[cfg(feature = "vsync")]
        let pump = !self.clock.painting || self.doc.needs_pump();
        #[cfg(not(feature = "vsync"))]
        let pump = true;
        if pump && self.doc.pump_timed(&mut **self.measure.borrow_mut()).views {
            self.invalidate_views();
        }
        self.queue_frame_theme();
        self.sync_materials(hwnd);
        self.poll_view_requests();
        // a resize (`WM_SIZE` draws here directly) moves the caret too: the
        // IME must follow at once, not at the next key
        self.queue_ime();
        self.sync_animation_timer(hwnd);
        self.sync_caret_timer(hwnd);
        // `type=system`: transparent clear, so DWM's own caption/Mica paint
        // and native buttons show through wherever the author's own content
        // doesn't opaquely cover - an opaque clear here suppresses DWM's
        // button compositing outright, regardless of any CSS (see
        // `Renderer::render`'s doc comment). Every other window keeps the
        // ordinary opaque clear.
        let clear = if matches!(
            self.chrome_mode,
            Some(rwg_engine::TitleChromeMode::System(_))
        ) {
            None
        } else {
            Some(self.doc.background())
        };
        let s = self.main.dpi_scale;
        let clip = clip_px.map(|r| {
            Rect::new(
                r.left as f32 / s,
                r.top as f32 / s,
                (r.right - r.left) as f32 / s,
                (r.bottom - r.top) as f32 / s,
            )
        });
        // Full-width, real-caption-height rect, forced transparent every
        // frame regardless of what painted there (`<body>`/`<html>`
        // included, not just the chrome title's own content) - see
        // `Renderer::render`'s doc comment on `punch`.
        // The chrome title's own foreground content (text, icons) must
        // survive `punch`'s blanket erase - only its *background* shouldn't
        // (ADR-0058 point 10; see `Renderer::render`'s doc comment on
        // `preserve`).
        let (punch, preserve) = if let Some(native_min_px) = native_min_px {
            // `max`, never the native minimum alone (ADR-0058's own "not yet
            // implemented" gap, closed here): a chrome title whose own laid-
            // out content is *taller* than the native cluster must grow both
            // the punch region and the real `extend_frame` margin to match,
            // or the excess is DWM-owned in name only - the app still paints
            // an ordinary opaque background there, and native buttons only
            // ever occupy the native-sized top slice regardless of how far
            // the punch reaches. `title_chrome_content_height` is `None`
            // before the first layout; `unwrap_or(0.0)` just falls back to
            // `native_min_px` alone for that one frame.
            let content_px =
                (self.doc.title_chrome_content_height().unwrap_or(0.0) * s).round() as i32;
            let top_px = native_min_px.max(content_px);
            // with material boxes the frame covers the whole window already
            if !self.whole_frame && top_px != self.last_extend_top {
                let _ = chrome::extend_frame(hwnd, top_px);
                self.last_extend_top = top_px;
            }
            let rect = Rect::new(0.0, 0.0, self.doc.viewport().w, top_px as f32 / s);
            let key = rwg_dom::html::title_of(&self.doc.dom(), self.doc.document())
                .map(rwg_dom::node_key);
            (Some(rect), key)
        } else {
            (None, None)
        };
        // Create the renderer first (that needs all of `self`), then draw
        // borrowing the two fields separately - the display list is read in
        // place, never copied (it was cloned every frame before).
        let lost = self.ensure_renderer(hwnd).is_some()
            && self.renderer.as_mut().is_some_and(|r| {
                let result = r.render(clear, self.doc.display_list(), clip, punch, preserve);
                #[cfg(feature = "vsync")]
                if result.is_ok() {
                    self.doc.frame_rendered(self.clock.pacing);
                }
                matches!(result, Err(ref e) if is_recreate_target(e))
            });
        if lost {
            self.renderer = RendererSlot::Down { retries: 0 };
            // SAFETY: plain Win32 call on this window's live handle; no pointers kept past the
            // call
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
        }
    }

    /// CSS `material` on boxes (ADR-0271): with any on the page the frame
    /// covers the whole window, so where a box cleared its pixels the
    /// backdrop shows. A window has one backdrop: its `<title material>`,
    /// else the first Windows name of the first box that has one; a box
    /// that names no Windows material, or another one, shows the window's,
    /// with a `host.material` warning once.
    fn sync_materials(&mut self, hwnd: HWND) {
        let boxes = self.doc.display_list().materials();
        let own = |names: &str| {
            names
                .split_ascii_whitespace()
                .find_map(|n| chrome::backdrop_of(&n.to_ascii_lowercase()))
        };
        if self.backdrop.is_none()
            && let Some(m) = boxes.iter().find_map(|b| own(&b.names))
            && chrome::set_backdrop_material(hwnd, m).is_ok()
        {
            self.backdrop = Some(m);
        }
        for b in &boxes {
            if own(&b.names) == self.backdrop || self.warned_materials.contains(&b.names) {
                continue;
            }
            self.warned_materials.push(b.names.clone());
            let why = if own(&b.names).is_some() {
                "a window has one backdrop: it shows the window's"
            } else {
                "not a material on Windows"
            };
            self.doc
                .diagnostics()
                .emit(rwg_diagnostics::Diagnostic::new(
                    rwg_diagnostics::DiagnosticLevel::Warn,
                    "host.material",
                    format!("material: {}: {why}", b.names),
                ));
        }
        let whole = !boxes.is_empty();
        if whole == self.whole_frame {
            return;
        }
        self.whole_frame = whole;
        let _ = match (whole, self.chrome_mode) {
            (true, _) => chrome::extend_frame_whole(hwnd, true),
            // the strip's own margin, extended again below
            (false, Some(rwg_engine::TitleChromeMode::System(_))) => {
                self.last_extend_top = -1;
                Ok(())
            }
            (false, Some(rwg_engine::TitleChromeMode::Custom)) => chrome::extend_frame(hwnd, 0),
            (false, None) => chrome::extend_frame_whole(hwnd, false),
        };
    }

    fn client_size_px(&self, hwnd: HWND) -> Size {
        let mut rc = RECT::default();
        // SAFETY: plain Win32 call on this window's live handle; no pointers kept past the call;
        // `rc` is a live local
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        Size::new((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32)
    }

    fn to_engine_point(&self, x: i32, y: i32) -> Point {
        Point::new(
            x as f32 / self.main.dpi_scale,
            y as f32 / self.main.dpi_scale,
        )
    }

    /// As `Input`'s `arm_mouse_leave`, but for `WM_NCMOUSELEAVE` - needed so
    /// `:hover` clears correctly on a custom-chrome titlebar button when the
    /// cursor leaves it into ordinary client space (`TME_NONCLIENT` is a
    /// separate arm/consume cycle from the plain `TME_LEAVE` request above).
    fn arm_nc_mouse_leave(&mut self, hwnd: HWND) {
        if self.nc_mouse_tracked {
            return;
        }
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE | TME_NONCLIENT,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `tme` is a live, initialised TRACKMOUSEEVENT with `cbSize` set
        if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
            self.nc_mouse_tracked = true;
        }
    }

    /// Cache the cursor shape for whatever is now under the pointer. Called
    /// right after every `pointer_moved` so `WM_SETCURSOR` (which must not touch
    /// the engine) can just read it.
    fn sync_cursor(&mut self) {
        self.cursor = self.doc.cursor();
    }
}

/// Current keyboard modifier state (`GetKeyState`, valid in any message).
fn mods_now() -> rwg_engine::Modifiers {
    // SAFETY: GetKeyState: plain FFI call, no pointers
    let down = |vk: i32| unsafe { (GetKeyState(vk) as u16 & 0x8000) != 0 };
    rwg_engine::Modifiers {
        shift: down(0x10),              // VK_SHIFT
        ctrl: down(0x11),               // VK_CONTROL
        alt: down(0x12),                // VK_MENU
        meta: down(0x5B) || down(0x5C), // VK_LWIN / VK_RWIN
        // AltGr arrives as the right Alt plus a left Control Windows
        // synthesizes (ADR-0165)
        alt_graph: down(0xA5) && down(0xA2), // VK_RMENU, VK_LCONTROL
    }
}

/// Load the OS cursor for a resolved [`CursorIcon`] (from the CSS `cursor`
/// property). `Hidden` -> a null `HCURSOR`, which `SetCursor` treats as
/// "no cursor". Cursors that Win32 has no stock icon for fall back to `Move` /
/// `Default` upstream in `CursorIcon::from_css`.
fn os_cursor(icon: rwg_engine::CursorIcon) -> Option<HCURSOR> {
    use rwg_engine::CursorIcon as C;
    let name = match icon {
        C::Default => IDC_ARROW,
        C::Pointer => IDC_HAND,
        C::Text => IDC_IBEAM,
        C::Wait => IDC_WAIT,
        C::Progress => IDC_APPSTARTING,
        C::Help => IDC_HELP,
        C::Crosshair => IDC_CROSS,
        C::Move => IDC_SIZEALL,
        C::NotAllowed => IDC_NO,
        C::EwResize => IDC_SIZEWE,
        C::NsResize => IDC_SIZENS,
        C::NeswResize => IDC_SIZENESW,
        C::NwseResize => IDC_SIZENWSE,
        C::Hidden => return None, // SetCursor(None) hides the pointer
    };
    // SAFETY: system cursor by predefined id; no module handle or pointers involved
    unsafe { LoadCursorW(None, name).ok() }
}

/// Currently-held mouse buttons as a DOM `buttons` bitmask.
fn buttons_now() -> u8 {
    // SAFETY: GetKeyState: plain FFI call, no pointers
    let down = |vk: i32| unsafe { (GetKeyState(vk) as u16 & 0x8000) != 0 };
    let mut b = 0;
    if down(0x01) {
        b |= rwg_engine::events::buttons::LEFT;
    }
    if down(0x02) {
        b |= rwg_engine::events::buttons::RIGHT;
    }
    if down(0x04) {
        b |= rwg_engine::events::buttons::MIDDLE;
    }
    b
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    #[cfg(feature = "system-dialogs")]
    if let Some(result) = crate::system_dialogs::intercept(hwnd, msg, wparam, lparam) {
        return result;
    }
    // SAFETY: called by the system with a valid HWND and that message's parameters. Win32 calls
    // here act on `hwnd`; the message-specific LPARAM casts follow each message's documented
    // layout; the state behind GWLP_USERDATA follows `win_util`'s contract, and calls that
    // re-enter this procedure are deferred to `run_deferred` (ADR-0067)
    unsafe {
        // on the stack until it returns (ADR-0214)
        let busy = crate::platform::enter(hwnd);
        // Documented pattern for a DWM-extended frame: give the DWM first refusal
        // on *every* message (Snap Layouts flyout tracking, the extended frame's
        // own non-client painting live here) - for a window that never called
        // `DwmExtendFrameIntoClientArea`, or for messages it has no opinion on, it
        // just reports "not handled" and costs one cheap out-of-process call.
        let mut dwm_result = LRESULT(0);
        if DwmDefWindowProc(hwnd, msg, wparam, lparam, &mut dwm_result).as_bool() {
            return dwm_result;
        }
        if msg == WM_ACTIVATE && busy.defer_activation(hwnd, wparam, lparam) {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        if msg == WM_NCCREATE {
            // `WM_NCCALCSIZE` - which decides the custom-chrome client/non-client
            // split (point 4) - is sent *before* `WM_CREATE`, as part of the same
            // window-creation sequence `WM_NCCREATE` opens. `GWLP_USERDATA` has to
            // be set here, this early, or that first `WM_NCCALCSIZE` finds no
            // `AppState` yet, falls through to `DefWindowProc`'s ordinary sizing,
            // and the window is stuck with a real native caption strip no later
            // `DwmExtendFrameIntoClientArea` call fixes on its own.
            // SAFETY: WM_NCCREATE's lparam; `lpCreateParams` is the
            // `Box<AppState>` leaked by `create`
            attach_state(hwnd, lparam);
            if let Some(state) = state_mut::<AppState>(hwnd) {
                state.main.hwnd = hwnd;
                #[cfg(feature = "system-dialogs")]
                crate::platform::remember(state.window, hwnd, state.chrome_mode.is_some());
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }

        // SAFETY: GWLP_USERDATA is empty or this window's AppState, attached
        // at WM_NCCREATE (see `win_util`).
        let Some(state) = state_mut::<AppState>(hwnd) else {
            // before WM_NCCREATE / after WM_DESTROY
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };

        if msg == WM_CREATE {
            let dpi = GetDpiForWindow(hwnd).max(96) as f32;
            state.main.dpi_scale = dpi / 96.0;
            // UI Automation is set up before any `WM_GETOBJECT` (ADR-0201)
            #[cfg(feature = "a11y")]
            {
                state.a11y = Some(crate::a11y::A11y::new(hwnd, hwnd, None));
            }
            let size_px = state.client_size_px(hwnd);
            let vp = Size::new(
                size_px.w / state.main.dpi_scale,
                size_px.h / state.main.dpi_scale,
            );
            state.doc.set_viewport(vp);
            // `prefers-color-scheme` should reflect the real OS theme
            // regardless of chrome mode - it's a general CSS feature, not
            // something only `type=system` windows should get right. Only an
            // explicit `type=system-light`/`system-dark` overrides it with a
            // fixed answer; every other case (plain title, `type=custom`, bare
            // `type=system`) tracks Windows' own current setting.
            state
                .doc
                .set_dark_mode(chrome::effective_dark_mode(state.chrome_mode));
            if let Some(mode) = state.chrome_mode {
                if let rwg_engine::TitleChromeMode::System(pref) = mode {
                    // Bootstrap the frame before the first CSS pump (ADR-0058).
                    // Post-pump synchronization applies the effective CSS
                    // scheme, with forced title modes taking priority (ADR-0300).
                    // DWM has no way
                    // to infer our titlebar content's own color on its own -
                    // without this the native button glyphs can render
                    // dark-on-dark, effectively invisible, found live before
                    // this was configurable at all.
                    let dark = chrome::resolve_dark(pref);
                    if let Err(e) = chrome::set_dark_mode(hwnd, dark) {
                        state
                            .doc
                            .diagnostics()
                            .emit(rwg_diagnostics::Diagnostic::new(
                                rwg_diagnostics::DiagnosticLevel::Error,
                                "win.chrome",
                                format!("DWMWA_USE_IMMERSIVE_DARK_MODE failed: {e}"),
                            ));
                    }
                    // Deliberately does *not* call `chrome::extend_frame` here -
                    // WM_ACTIVATE does, exclusively. Calling it this early (before
                    // the window's first activation) reliably leaves DWM painting
                    // no native buttons at all, even though the margin call
                    // itself succeeds with no error; found live, by comparing
                    // against a minimal non-rwg repro where removing this exact
                    // call was what made the buttons appear. `type=custom` has no
                    // such requirement (it draws every button itself) and keeps
                    // extending here, unchanged.
                } else {
                    if let Err(e) = chrome::extend_frame(hwnd, 0) {
                        state
                            .doc
                            .diagnostics()
                            .emit(rwg_diagnostics::Diagnostic::new(
                                rwg_diagnostics::DiagnosticLevel::Error,
                                "win.chrome",
                                format!("DwmExtendFrameIntoClientArea failed: {e}"),
                            ));
                    }
                }
                // The window's very first `WM_NCCALCSIZE` (already answered, above
                // this handler runs) arrives with `wParam = FALSE` - a plain
                // proposed-rect query, not the `NCCALCSIZE_PARAMS` form our own
                // handler customizes - so it always gets the OS's stock
                // caption-and-border layout regardless of visibility. `create`'s
                // `SetWindowPos(..., SWP_FRAMECHANGED)`, right after `AppState`
                // becomes reachable, forces the real recalc this needs; the
                // window is already visible by then (`WS_VISIBLE` baked into its
                // creation style), no separate show step involved.
            }
            // `render_now` creates the renderer via `ensure_renderer` and draws the
            // first frame; a failed create leaves the slot `Down` for the next
            // paint. `type=system` deliberately waits for the first real
            // `WM_PAINT`: the caller applies `DWMWA_SYSTEMBACKDROP_TYPE` only
            // after `CreateWindowExW` returns, and creating a D2D surface from a
            // creation-time message can make it win the caption compositing race.
            // Custom/ordinary windows keep their existing eager first paint.
            if !matches!(
                state.chrome_mode,
                Some(rwg_engine::TitleChromeMode::System(_))
            ) {
                state.render_now(hwnd, None);
            }
            return LRESULT(0);
        }

        // the custom title bar's pointer events come from this window, not a
        // view's (ADR-0188; the client area's: `input::on_input`)
        if matches!(
            msg,
            WM_NCMOUSEMOVE | WM_NCLBUTTONDOWN | WM_NCLBUTTONUP | WM_NCMOUSELEAVE
        ) {
            state.doc.set_pointer_view(None);
        }
        // UI Automation asks for the tree (ADR-0201). The answer is turned
        // into an `LRESULT` after the last use of `state`: that may send
        // `WM_GETOBJECT` again, re-entering this procedure.
        #[cfg(feature = "a11y")]
        if msg == WM_GETOBJECT {
            let scale = state.main.dpi_scale;
            let answer = match &mut state.a11y {
                Some(a) => a.get_object(&state.doc, scale, wparam, lparam),
                None => None,
            };
            return match answer {
                Some(a) => a.into(),
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            };
        }
        let result = 'msg: {
            match msg {
                WM_ERASEBKGND => {
                    // We paint every pixel in WM_PAINT; suppress GDI's flash-erase.
                    LRESULT(1)
                }
                WM_NCCALCSIZE if wparam.0 != 0 && state.chrome_mode.is_some() => {
                    // wParam != 0: we get to decide the new client rect ourselves
                    // (ADR-0058, point 4). Leaving `rgrc[0]` at the *proposed window*
                    // rect on `top` is what makes the client area reach the window's
                    // real top edge; trimming the other three sides keeps the
                    // ordinary resize border (and `DefWindowProc`'s cursor handling
                    // for it) on those sides for free.
                    let params = &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS);
                    let dpi = GetDpiForWindow(hwnd).max(96);
                    let frame_x = GetSystemMetricsForDpi(SM_CXFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let frame_y = GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    params.rgrc[0] =
                        chrome::trim_for_custom_chrome(params.rgrc[0], frame_x, frame_y);
                    LRESULT(0)
                }
                WM_NCHITTEST if state.chrome_mode.is_some() => {
                    // WM_NCHITTEST's lParam is *screen* coordinates, unlike the
                    // client mouse messages below.
                    let (sx, sy) = lparam_xy(lparam);
                    let mut pt = POINT { x: sx, y: sy };
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let dpi = GetDpiForWindow(hwnd).max(96);
                    let band = GetSystemMetricsForDpi(SM_CYFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let frame_x = GetSystemMetricsForDpi(SM_CXFRAME, dpi)
                        + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi);
                    let mut rc = RECT::default();
                    let _ = GetClientRect(hwnd, &mut rc);
                    if !IsZoomed(hwnd).as_bool()
                        && let Some(code) =
                            chrome::top_resize_hit_test(pt.x, pt.y, band, frame_x * 2, rc.right)
                    {
                        break 'msg LRESULT(code as isize);
                    }
                    let p = state.to_engine_point(pt.x, pt.y);
                    match chrome::hit_test_code(state.doc.hit_test_chrome(p)) {
                        Some(code) => LRESULT(code as isize),
                        None => DefWindowProcW(hwnd, msg, wparam, lparam),
                    }
                }
                WM_NCMOUSEMOVE
                    if state.chrome_mode == Some(rwg_engine::TitleChromeMode::Custom) =>
                {
                    // Always bridged, regardless of hit - unlike the button-only
                    // gate below, plain movement never needs `DefWindowProc` to see
                    // it (dragging/resizing only *starts* from `WM_NCLBUTTONDOWN`;
                    // a modal move/resize loop then reads mouse input directly, not
                    // through this wndproc). Gating this the same way broke `:hover`
                    // instead: moving off a button across the bare `drag` background
                    // stopped reaching the engine entirely, so `:hover` stuck on the
                    // button until the cursor happened to land back on ordinary
                    // client territory (found live).
                    let (sx, sy) = lparam_xy(lparam);
                    let mut pt = POINT { x: sx, y: sy };
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let p = state.to_engine_point(pt.x, pt.y);
                    state.arm_nc_mouse_leave(hwnd);
                    state.main.mouse = p;
                    if state.doc.pointer_moved(p, mods_now(), buttons_now()) {
                        state.pump_and_present(hwnd);
                    }
                    state.sync_cursor();
                    state.sync_tooltip(hwnd);
                    LRESULT(0)
                }
                WM_NCLBUTTONDOWN | WM_NCLBUTTONUP
                    if state.chrome_mode == Some(rwg_engine::TitleChromeMode::Custom) =>
                {
                    // Bridge these into the exact same pointer pipeline ordinary
                    // client messages use (ADR-0058, point 3) - same screen -> client
                    // -> engine-px conversion the client-side handlers below already
                    // do, just fed from a different message source - but *only* for
                    // a real button hit. `drag` (-> `HTCAPTION`) and the resize border
                    // (-> `HTLEFT`/`HTRIGHT`/`HTTOP`/`HTBOTTOM`/corners, point 4) both
                    // need `DefWindowProc`'s own native move/resize state machine to
                    // actually see `WM_NCLBUTTONDOWN` - swallowing it here for every
                    // non-client point (an earlier version of this arm did) silently
                    // broke both window-dragging and mouse-resize, since neither
                    // ever got a `WM_NCLBUTTONDOWN` to start from. `type=system`
                    // never reaches here at all (the `if` above only matches
                    // `Custom`); it leaves these to `DwmDefWindowProc`/`DefWindowProc`
                    // at the top of this function regardless of hit.
                    // any press (a caption drag included) dismisses a hover tip
                    state.dismiss_tip(hwnd);
                    let (sx, sy) = lparam_xy(lparam);
                    let mut pt = POINT { x: sx, y: sy };
                    let _ = ScreenToClient(hwnd, &mut pt);
                    let p = state.to_engine_point(pt.x, pt.y);
                    let hit = state.doc.hit_test_chrome(p);
                    if !matches!(
                        hit,
                        rwg_engine::ChromeHit::Minimize
                            | rwg_engine::ChromeHit::Maximize
                            | rwg_engine::ChromeHit::Close
                    ) {
                        break 'msg DefWindowProcW(hwnd, msg, wparam, lparam);
                    }
                    state.main.mouse = p;
                    let changed = if msg == WM_NCLBUTTONDOWN {
                        state
                            .doc
                            .pointer_down(p, rwg_engine::MouseButton::Left, mods_now())
                    } else {
                        state
                            .doc
                            .pointer_up(p, rwg_engine::MouseButton::Left, mods_now())
                    };
                    if changed {
                        state.pump_and_present(hwnd);
                    }
                    state.sync_cursor();
                    LRESULT(0)
                }
                WM_NCMOUSELEAVE
                    if state.chrome_mode == Some(rwg_engine::TitleChromeMode::Custom) =>
                {
                    state.nc_mouse_tracked = false; // request consumed; re-arm on next NC move
                    if state.doc.pointer_left() {
                        state.pump_and_present(hwnd);
                    }
                    LRESULT(0)
                }
                WM_ACTIVATE | WM_APP_ACTIVATION => {
                    if matches!(
                        state.chrome_mode,
                        Some(rwg_engine::TitleChromeMode::System(_))
                    ) {
                        // Defensive re-assertion: DWM's own decision to keep drawing
                        // native caption buttons over an extended, fully-custom
                        // client area is tied to the margin from `extend_frame`, and
                        // re-applying it on every activation is cheap insurance
                        // against DWM dropping it on a focus change - unconditional,
                        // unlike `render_now`'s own change-gated re-application
                        // (`last_extend_top`), since the thing being defended against
                        // here is DWM silently forgetting the margin on its own, not
                        // rwg forgetting to update it. Runs *before* the window's
                        // very first paint below - order matters here.
                        //
                        // `max(native cluster, chrome title's own laid-out content
                        // height)`, same formula `render_now` uses (ADR-0058 point
                        // 8) - before the first paint `title_chrome_content_height`
                        // is `None`, so this floors to the native cluster alone,
                        // identical to pre-content-aware behavior. An earlier
                        // attempt at this exact `max` (without also growing
                        // `render_now`'s `punch` region to match) measured a
                        // too-generous margin turning off native button compositing
                        // entirely (45px vs. the real 37px cluster) - the punch
                        // region left un-grown meant the app was still painting an
                        // ordinary opaque background under the extra margin, which
                        // is what actually broke it, not the margin size itself.
                        let fallback = chrome::system_caption_height(hwnd).unwrap_or(0);
                        let native_min = chrome::caption_metrics(hwnd, fallback).height;
                        let content_px = (state.doc.title_chrome_content_height().unwrap_or(0.0)
                            * state.main.dpi_scale)
                            .round() as i32;
                        let top = native_min.max(content_px);
                        // with material boxes, the whole window (ADR-0271):
                        // the strip's margin alone left them black inactive
                        if state.whole_frame {
                            let _ = chrome::extend_frame_whole(hwnd, true);
                        } else {
                            let _ = chrome::extend_frame(hwnd, top);
                        }
                        state.last_extend_top = top;
                    } else if state.whole_frame {
                        let _ = chrome::extend_frame_whole(hwnd, true);
                    }
                    state.activated(hwnd, wparam, lparam);
                    if msg == WM_ACTIVATE {
                        DefWindowProcW(hwnd, msg, wparam, lparam)
                    } else {
                        LRESULT(0)
                    }
                }
                WM_NCACTIVATE if state.chrome_mode == Some(rwg_engine::TitleChromeMode::Custom) => {
                    // The classic extended-frame flicker fix: don't let DefWindowProc
                    // repaint a non-client area that (per WM_NCCALCSIZE, point 4)
                    // barely exists any more. `WM_ACTIVATE` above already drives
                    // `:window-inactive` / activate-deactivate, so nothing is lost by
                    // skipping the default handling here.
                    LRESULT(1)
                }
                WM_CLOSE => {
                    // its hook and the application's, and with the main
                    // window every other one's (ADR-0214)
                    if rwg_engine::window::close_requested(state.window, &mut state.doc) {
                        state.deferred.push_back(Deferred::Destroy);
                    }
                    LRESULT(0)
                }
                windows::Win32::UI::WindowsAndMessaging::WM_MOVE => {
                    #[cfg(feature = "vsync")]
                    if state.clock.moved(hwnd) {
                        state.sync_animation_timer(hwnd);
                    }
                    if state.doc.popup().is_some() || state.doc.select_picker().is_some() {
                        state.doc.close_popups();
                        state.pump_and_present(hwnd);
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_SIZE => {
                    #[cfg(feature = "vsync")]
                    state.sync_animation_timer(hwnd);
                    if state.doc.popup().is_some() || state.doc.select_picker().is_some() {
                        state.doc.close_popups();
                        state.pump_and_present(hwnd);
                    }
                    let size_px = state.client_size_px(hwnd);
                    if size_px.w >= 1.0 && size_px.h >= 1.0 {
                        let vp = Size::new(
                            size_px.w / state.main.dpi_scale,
                            size_px.h / state.main.dpi_scale,
                        );
                        state.doc.set_viewport(vp);
                        state.renderer.arm_retry();
                        if let Some(r) = state.renderer.as_mut()
                            && r.resize(vp, state.main.dpi_scale).is_err()
                        {
                            // device lost during resize - rebuild on the next frame
                            state.renderer = RendererSlot::Down { retries: 0 };
                        }
                        if matches!(
                            state.chrome_mode,
                            Some(rwg_engine::TitleChromeMode::System(_))
                        ) {
                            // Keep the D2D target lazy for system chrome. In
                            // particular, creation-time `WM_SIZE` can precede the
                            // caller's post-create backdrop setup. A normal WM_PAINT
                            // will create and draw the target after that setup.
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        } else {
                            // draw synchronously so the resized edges are never stale
                            state.render_now(hwnd, None);
                        }
                    }
                    LRESULT(0)
                }
                WM_DPICHANGED => {
                    // wparam.LOWORD = new DPI; lparam = *const RECT with the size/pos
                    // Windows recommends for the new monitor. Apply it - the resulting
                    // WM_SIZE re-derives the viewport and resizes the renderer (its calc
                    // reads `dpi_scale`, so update that first).
                    let dpi = (wparam.0 & 0xFFFF) as u32;
                    state.main.dpi_scale = (dpi.max(96) as f32) / 96.0;
                    let rc = *(lparam.0 as *const RECT);
                    state.deferred.push_back(Deferred::MoveTo(rc));
                    LRESULT(0)
                }
                WM_APP_SETTINGS => {
                    // the host read the system settings again (ADR-0221):
                    // the caret blink and the animation effects always; the
                    // dark/light setting unless the page fixes its chrome
                    // (`type=system-light` / `-dark`)
                    let fixed = match state.chrome_mode {
                        Some(rwg_engine::TitleChromeMode::System(
                            p @ (rwg_engine::ThemePreference::Light
                            | rwg_engine::ThemePreference::Dark),
                        )) => Some(p == rwg_engine::ThemePreference::Dark),
                        _ => None,
                    };
                    let s = crate::system::current();
                    let repaint = crate::system::apply(&mut state.doc, s, fixed);
                    // DWM follows the used CSS scheme after the pump, not the
                    // incoming OS preference (which CSS may override).
                    if repaint {
                        state.pump_and_present(hwnd);
                    }
                    LRESULT(0)
                }
                #[cfg(feature = "vsync")]
                crate::frame_clock::TICK => {
                    state.clock.receive(hwnd, &state.doc, wparam.0, lparam.0);
                    state.sync_animation_timer(hwnd);
                    LRESULT(0)
                }
                #[cfg(feature = "vsync")]
                windows::Win32::UI::WindowsAndMessaging::WM_SHOWWINDOW
                | windows::Win32::UI::WindowsAndMessaging::WM_DISPLAYCHANGE
                | windows::Win32::UI::WindowsAndMessaging::WM_POWERBROADCAST => {
                    if msg == windows::Win32::UI::WindowsAndMessaging::WM_SHOWWINDOW {
                        state.clock.hidden = wparam.0 == 0;
                    }
                    state.clock.reset();
                    state.sync_animation_timer(hwnd);
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                WM_PAINT => {
                    #[cfg(feature = "vsync")]
                    let tick = state.clock.begin_paint(&state.doc);
                    #[cfg(feature = "vsync")]
                    if tick {
                        state.doc.begin_animation_frame();
                        state.pump_and_present(hwnd);
                    }
                    let mut ps = PAINTSTRUCT::default();
                    let _hdc = BeginPaint(hwnd, &mut ps);
                    // `rcPaint` is the union of every pending `InvalidateRect`. Empty =>
                    // nothing invalid (e.g. the no-op `WM_PAINT` that trails a
                    // `WM_SIZE` shrink) - skip. A full-surface rect renders everything;
                    // a strip renders just the strip (`render()` filters it).
                    let empty =
                        ps.rcPaint.right <= ps.rcPaint.left || ps.rcPaint.bottom <= ps.rcPaint.top;
                    if !empty {
                        state.render_now(hwnd, Some(ps.rcPaint));
                    }
                    let _ = EndPaint(hwnd, &ps);
                    #[cfg(feature = "vsync")]
                    if tick {
                        state.clock.finish_paint();
                        state.sync_animation_timer(hwnd);
                    }
                    LRESULT(0)
                }
                WM_TIMER if wparam.0 == ANIMATION_TIMER => {
                    // A deadline is independent of the display link.
                    #[cfg(feature = "vsync")]
                    if state.clock.pacing == rwg_engine::FramePacing::Timer {
                        state.doc.begin_animation_frame();
                    }
                    state.pump_and_present(hwnd);
                    LRESULT(0)
                }
                WM_TIMER if wparam.0 == CARET_BLINK_TIMER => {
                    // flip the caret's blink phase; only repaints (incrementally) when
                    // an editable field is actually focused.
                    if state.doc.blink_caret() {
                        state.pump_and_present(hwnd);
                    }
                    LRESULT(0)
                }
                #[cfg(feature = "a11y")]
                WM_SETFOCUS | WM_KILLFOCUS => {
                    if let Some(a) = &mut state.a11y
                        && let Some(events) = a.window_focus(msg == WM_SETFOCUS)
                    {
                        state.deferred.push_back(Deferred::A11yEvents(events));
                    }
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                }
                #[cfg(feature = "a11y")]
                WM_TIMER if wparam.0 == crate::a11y::A11Y_TIMER => {
                    let _ = KillTimer(Some(hwnd), crate::a11y::A11Y_TIMER);
                    let scale = state.main.dpi_scale;
                    if let Some(a) = &mut state.a11y
                        && let Some(events) = a.send_held(&state.doc, scale)
                    {
                        state.deferred.push_back(Deferred::A11yEvents(events));
                    }
                    for v in &mut state.views {
                        if let Some(events) = v.a11y.send_held(&state.doc, v.input.dpi_scale) {
                            state.deferred.push_back(Deferred::A11yEvents(events));
                        }
                    }
                    LRESULT(0)
                }
                #[cfg(feature = "a11y")]
                crate::a11y::WM_APP_A11Y_ACTION => {
                    let mut pump = match &mut state.a11y {
                        Some(a) => a.run_actions(&mut state.doc),
                        None => false,
                    };
                    for v in &mut state.views {
                        pump |= v.a11y.run_actions(&mut state.doc);
                    }
                    if pump {
                        state.pump_and_present(hwnd);
                    }
                    LRESULT(0)
                }
                WM_APP_RESOURCE_READY => {
                    // A background load finished on a worker thread (ADR-0041), or a
                    // `DocumentRemote` posted a task (ADR-0061); pump picks up every
                    // completion / task queued so far, not just the one that
                    // triggered this particular wake-up.
                    state.pump_and_present(hwnd);
                    LRESULT(0)
                }
                WM_DESTROY => {
                    state.doc.finish_unload(rwg_engine::UnloadReason::Code);
                    let _ = KillTimer(Some(hwnd), CARET_BLINK_TIMER);
                    let _ = KillTimer(Some(hwnd), ANIMATION_TIMER);
                    state.main.tooltip.clear(hwnd, &mut state.doc);
                    let window = state.window;
                    // reclaim and drop the box; `state` isn't used past this point
                    drop(take_state::<AppState>(hwnd));
                    busy.destroyed(hwnd);
                    // the host's policy decides what's next (ADR-0214)
                    crate::platform::forget(window);
                    rwg_engine::window::window_destroyed(window);
                    LRESULT(0)
                }
                // the input every window of the document shares (ADR-0188)
                _ => input::on_input(state, hwnd, msg, wparam, lparam)
                    .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam)),
            }
        };
        // `state` is dead from here on: the queued calls re-enter this
        // procedure, and `Destroy` frees the state.
        #[cfg(feature = "system-drag-drop")]
        if msg == WM_DESTROY {
            crate::drag_drop::revoke(hwnd);
        }
        run_deferred(hwnd);
        result
    }
}

/// Perform the calls handlers queued in [`AppState::deferred`], in order.
/// Each step borrows the state only to read what it needs and drops the
/// borrow before the re-entrant call; a step that frees the window
/// (`Destroy`) ends the loop (`state_mut` finds no state).
unsafe fn run_deferred(hwnd: HWND) {
    // SAFETY: the caller owns this live window procedure; no state borrow is
    // retained across any native call below (ADR-0308).
    let Some(state) = (unsafe { state_mut::<AppState>(hwnd) }) else {
        return;
    };
    if state.draining_deferred || state.deferred.is_empty() {
        return;
    }
    state.draining_deferred = true;
    let _drain = DeferredDrain {
        hwnd,
        window: state.window,
    };
    loop {
        // Every `state_mut` in this loop: GWLP_USERDATA holds this window's
        // AppState or nothing, and no other borrow of it is live - the
        // handler's ended before this ran, and a re-entrant invocation's
        // ends before the call that re-entered returns.
        // SAFETY: as above
        let op = unsafe { state_mut::<AppState>(hwnd) }.and_then(|s| s.deferred.pop_front());
        let Some(op) = op else {
            return;
        };
        match op {
            // no borrow of the state is live while IMM re-enters
            Deferred::Ime(window, ops) => crate::ime::apply(window, ops),
            // SAFETY: no borrow of the state is live while the windows re-enter
            Deferred::View(req) => unsafe { view_window::apply(hwnd, req) },
            // SAFETY: plain Win32 calls on live handles; no borrow of the
            // state is live across the `WM_CAPTURECHANGED` they send
            Deferred::Capture(Some(window)) => unsafe {
                let _ = SetCapture(window);
            },
            Deferred::Capture(None) => {
                // not while one of the windows drags its scrollbar: that
                // drag holds the capture itself
                // SAFETY: as above
                let own = unsafe { state_mut::<AppState>(hwnd) }.is_some_and(|s| {
                    s.main.sb_drag.is_some() || s.views.iter().any(|v| v.input.sb_drag.is_some())
                });
                if !own {
                    // SAFETY: as above
                    let _ = unsafe { ReleaseCapture() };
                }
            }
            #[cfg(feature = "a11y")]
            Deferred::A11yEvents(events) => events.raise(),
            // SAFETY: plain Win32 call on this window's live handle; no pointers kept past the
            // call; no borrow of the state is live while it re-enters
            Deferred::ShowWindow(cmd) => unsafe {
                let _ = ShowWindow(hwnd, cmd);
            },
            Deferred::MoveTo(rc) => {
                // SAFETY: plain Win32 call; the WM_SIZE it sends re-derives
                // the viewport and resizes the renderer
                let moved = unsafe {
                    SetWindowPos(
                        hwnd,
                        Some(HWND_TOP),
                        rc.left,
                        rc.top,
                        rc.right - rc.left,
                        rc.bottom - rc.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    )
                };
                // couldn't move the window - fall back to resizing in place
                if moved.is_err()
                    // SAFETY: GWLP_USERDATA holds this window's AppState or nothing, and no other
                    // borrow of it is live (see above)
                    && let Some(state) = unsafe { state_mut::<AppState>(hwnd) }
                {
                    let size_px = state.client_size_px(hwnd);
                    let vp = Size::new(
                        size_px.w / state.main.dpi_scale,
                        size_px.h / state.main.dpi_scale,
                    );
                    state.doc.set_viewport(vp);
                    state.renderer.arm_retry();
                    if let Some(r) = state.renderer.as_mut()
                        && r.resize(vp, state.main.dpi_scale).is_err()
                    {
                        state.renderer = RendererSlot::Down { retries: 0 };
                    }
                    // SAFETY: plain Win32 call on this window's live handle; no pointers kept past
                    // the call
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            // SAFETY: no borrow of the state is live; its WM_DESTROY frees it, and the next
            // `state_mut` finds nothing
            Deferred::Destroy => unsafe {
                before_destroy(hwnd);
                let _ = DestroyWindow(hwnd);
            },
            // SAFETY: no borrow of the state is live across the DWM calls; the views' handles
            // are copied out first
            Deferred::DarkFrame(dark) => unsafe {
                let mut frames = vec![hwnd];
                if let Some(s) = state_mut::<AppState>(hwnd) {
                    frames.extend(s.views.iter().map(|v| v.input.hwnd));
                }
                for h in frames {
                    let _ = chrome::set_dark_mode(h, dark);
                }
            },
            // SAFETY: no borrow of the state is live across the `WM_SETTEXT` it sends; the
            // string outlives the call
            Deferred::Title(title) => unsafe {
                let w = w0(&title);
                let _ = windows::Win32::UI::WindowsAndMessaging::SetWindowTextW(
                    hwnd,
                    PCWSTR(w.as_ptr()),
                );
            },
        }
    }
}

/// Reset the drain on normal exit and unwind, without retaining an AppState
/// reference through native re-entry or touching an already destroyed owner.
struct DeferredDrain {
    hwnd: HWND,
    window: rwg_engine::Window,
}
impl Drop for DeferredDrain {
    fn drop(&mut self) {
        if !self.window.is_open() {
            return;
        }
        // SAFETY: the generation is still live; re-derive its state after native
        // calls, and verify identity before resetting (the owner may have closed).
        if let Some(state) = unsafe { state_mut::<AppState>(self.hwnd) }
            && state.window == self.window
        {
            state.draining_deferred = false;
        }
    }
}
