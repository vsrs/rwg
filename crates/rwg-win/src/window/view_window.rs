//! Views in windows of their own (ADR-0188): a `<dialog>` opened with
//! `showModal({ window: true })` shows in an owned top-level window. The
//! element stays in the page's one [`Document`](rwg_engine::Document),
//! which the page's window owns; this window draws the view's display
//! list with a renderer of its own and routes its input back to the
//! document, its pointer in its own client coordinates
//! (`Document::set_pointer_view`).
//!
//! A `<select>`'s dropdown is a view too (ADR-0222): its `<rwg-picker>`
//! shows in an owned popup without a caption that's never activated, so the
//! `<select>` keeps the keyboard; placed against the `<select>`, it holds
//! the pointer's capture, and a press outside it, a wheel outside it or a
//! lost capture closes it.
//!
//! A hover tip is one as well (ADR-0223): its `<rwg-tip>` shows under the
//! pointer in a popup that's never activated and is transparent to the
//! mouse, sized by [`crate::tooltip::fit_tip`].
//!
//! The view window keeps a small state of its own (its owner, the view's
//! root, its renderer) and reaches the document through the owner's
//! [`AppState`], where its [`Input`](super::input::Input) is: its input
//! takes the page's window's path (`input::on_input`), so it works the
//! same. The calls that re-enter a window procedure - creating, enabling,
//! destroying windows - run from the owner's [`run_deferred`], with no
//! borrow of either state live.

use super::*;
use rwg_dom::NodeId;
use std::sync::Once;
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUNDSMALL, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_DROPSHADOW, GetCursorPos, GetWindowRect, HTTRANSPARENT, MA_NOACTIVATE, SW_SHOW, SW_SHOWNA,
    WINDOW_STYLE, WM_LBUTTONDOWN, WM_MBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEHWHEEL, WM_NCHITTEST,
    WM_RBUTTONDOWN, WS_CAPTION, WS_EX_DLGMODALFRAME, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WS_SYSMENU,
};

/// A view window the page's window made, in [`AppState::views`].
pub(super) struct ViewEntry {
    pub(super) root: NodeId,
    popup_serial: Option<u64>,
    /// the window it disables while it shows (a modal one): the page's, or
    /// the modal view's under it
    pub(super) disables: Option<HWND>,
    /// its window and what it keeps for its input
    pub(super) input: super::input::Input,
    /// its UI Automation adapter (ADR-0211)
    #[cfg(feature = "a11y")]
    pub(super) a11y: crate::a11y::A11y,
}

/// What a view window keeps itself (`GWLP_USERDATA`).
struct ViewState {
    /// the page's window: its [`AppState`] has the document
    owner: HWND,
    root: NodeId,
    /// the window it's owned by, disabled while it shows if it's a modal
    /// dialog's
    parent: HWND,
    kind: Kind,
    renderer: Option<Renderer>,
    /// Ignore presentation-generated moves until the pointer really moves
    /// after keyboard initialization (ADR-0290). Screen pixels span views.
    initial_pointer: Option<POINT>,
}

fn keyboard_pointer(doc: &rwg_engine::Document, root: NodeId) -> Option<POINT> {
    let dom = doc.dom();
    if !dom
        .descendants_iter(root)
        .any(|n| dom.has_state(n, rwg_dom::StateKind::KeyboardHover))
    {
        return None;
    }
    let mut at = POINT::default();
    // SAFETY: a plain screen-position query with a live out-parameter.
    unsafe {
        GetCursorPos(&mut at).ok()?;
    }
    Some(at)
}

/// What a view window shows.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// a `<dialog>`, modal over its parent or not
    Dialog {
        modal: bool,
    },
    /// a `<select>`'s dropdown (ADR-0222)
    Picker {
        serial: u64,
    },
    Popup {
        serial: u64,
    },
    /// a hover tip (ADR-0223)
    Tip,
}

static CLASS: Once = Once::new();
const CLASS_NAME: &str = "rwg_view_class";
static PICKER_CLASS: Once = Once::new();
/// The dropdown's class (`xtask gui-smoke` and the screenshot skill look
/// windows up by it).
const PICKER_CLASS_NAME: &str = "rwg_select_popup_class";
static POPUP_CLASS: Once = Once::new();
const POPUP_CLASS_NAME: &str = "rwg_popup_class";
static TIP_CLASS: Once = Once::new();
/// The tip's class (`xtask gui-smoke` and the screenshot skill look
/// windows up by it).
const TIP_CLASS_NAME: &str = "rwg_tooltip_class";

/// CSS owns frameless view borders. Keep CS_DROPSHADOW and native clipping;
/// only suppress DWM's additional visible outline (ADR-0296).
fn configure_popup_frame(hwnd: HWND, small_corners: bool) {
    const COLOR_NONE: u32 = 0xffff_fffe;
    // SAFETY: attributes copy the live scalar buffers; no pointers are retained.
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            &COLOR_NONE as *const _ as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        if small_corners {
            let pref = DWMWCP_ROUNDSMALL;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const _ as *const c_void,
                std::mem::size_of_val(&pref) as u32,
            );
        }
    }
}

impl AppState {
    /// Queue the windows the document asked for since the last pump.
    pub(super) fn poll_view_requests(&mut self) {
        for req in self.doc.take_view_requests() {
            self.deferred.push_back(Deferred::View(req));
        }
    }

    /// Ask every view window to redraw (their lists were repainted).
    pub(super) fn invalidate_views(&self) {
        for v in &self.views {
            // SAFETY: plain Win32 call on a live window handle; it only
            // marks the window, nothing re-enters
            unsafe {
                let _ = InvalidateRect(Some(v.input.hwnd), None, false);
            }
        }
    }
}

/// Open or close a view window (from [`run_deferred`]: no borrow live).
///
/// # Safety
/// UI thread, `owner` the page's live window, no borrow of its state live.
pub(super) unsafe fn apply(owner: HWND, req: rwg_engine::ViewRequest) {
    // SAFETY: the caller's guarantees are theirs
    unsafe {
        match req {
            rwg_engine::ViewRequest::Open { root, title, modal } => {
                open(owner, root, &title, modal)
            }
            rwg_engine::ViewRequest::Picker {
                root,
                anchor,
                serial,
            } => open_picker(owner, root, anchor, serial),
            rwg_engine::ViewRequest::Popup {
                root,
                anchor,
                serial,
            } => open_popup(owner, root, anchor, serial),
            rwg_engine::ViewRequest::PopupClose { root, serial } => {
                close_instance(owner, root, Some(serial))
            }
            rwg_engine::ViewRequest::Tip { root } => open_tip(owner, root),
            rwg_engine::ViewRequest::Close { root } => close(owner, root),
        }
    }
}

/// The window style of a view window: a dialog's frame, a caption with a
/// close button.
fn style() -> WINDOW_STYLE {
    WS_POPUP | WS_CAPTION | WS_SYSMENU
}

const EX_STYLE: WINDOW_EX_STYLE = WS_EX_DLGMODALFRAME;

/// # Safety
/// As [`apply`].
unsafe fn open(owner: HWND, root: NodeId, title: &str, modal: bool) {
    crate::win_util::register_class_once(
        &CLASS,
        CLASS_NAME,
        WNDCLASS_STYLES(0),
        Some(view_wndproc),
    );
    // SAFETY: Win32 queries on the live owner; its state is borrowed only
    // until the window is created
    unsafe {
        let Some(s) = state_mut::<AppState>(owner) else {
            return;
        };
        if s.doc.dom().get(root).is_none() || s.doc.view_of(root) != Some(root) {
            return;
        }
        // the work area of the page's monitor, less the frame, is the most
        // the view may ask for
        let mon = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return;
        }
        let work = mi.rcWork;
        let dpi = GetDpiForWindow(owner).max(96);
        let scale = dpi as f32 / 96.0;
        let mut frame = RECT::default();
        let _ = AdjustWindowRectExForDpi(&mut frame, style(), false, EX_STYLE, dpi);
        let (fw, fh) = (frame.right - frame.left, frame.bottom - frame.top);
        let (ww, wh) = (work.right - work.left, work.bottom - work.top);
        // a modal one goes over the top modal view, if any: that's the
        // window it blocks
        let parent = if modal {
            s.views
                .iter()
                .rev()
                .find(|e| e.disables.is_some())
                .map_or(owner, |e| e.input.hwnd)
        } else {
            owner
        };
        let limits = Size::new(
            (ww - fw).max(1) as f32 / scale,
            (wh - fh).max(1) as f32 / scale,
        );
        let size = s
            .doc
            .view_content_size(&mut **s.measure.borrow_mut(), root, limits);
        // Measurement pumps remote tasks/timers. A fast job may already have
        // closed this view; retain its queued close and skip a stale native open.
        s.poll_view_requests();
        if s.doc.dom().get(root).is_none() || s.doc.view_of(root) != Some(root) {
            return;
        }
        let w = ((size.w * scale).ceil() as i32 + fw).min(ww);
        let h = ((size.h * scale).ceil() as i32 + fh).min(wh);
        // centred over its parent, inside the work area
        let mut or = RECT::default();
        let _ = GetWindowRect(parent, &mut or);
        let x = (or.left + (or.right - or.left - w) / 2).clamp(work.left, work.right - w);
        let y = (or.top + (or.bottom - or.top - h) / 2).clamp(work.top, work.bottom - h);

        let state = Box::new(ViewState {
            owner,
            root,
            parent,
            kind: Kind::Dialog { modal },
            renderer: None,
            initial_pointer: None,
        });
        let class = w0(CLASS_NAME);
        let title = w0(title);
        let raw = Box::into_raw(state);
        let Ok(hinstance) = GetModuleHandleW(None) else {
            drop(Box::from_raw(raw));
            return;
        };
        // the window joins `views` as it's made (`WM_NCCREATE`), so a
        // close queued behind this open finds it
        let made = CreateWindowExW(
            EX_STYLE,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            style(),
            x,
            y,
            w,
            h,
            Some(parent),
            None,
            Some(hinstance.into()),
            Some(raw as *const c_void),
        );
        let Ok(hwnd) = made else {
            // never attached (`win_util`): the box is still ours
            drop(Box::from_raw(raw));
            return;
        };
        // closed already, while it was being made
        let dark = state_mut::<AppState>(owner).and_then(|s| {
            s.views
                .iter()
                .any(|e| e.input.hwnd == hwnd)
                .then(|| s.frame_dark_scheme())
        });
        let Some(dark) = dark else {
            return;
        };
        // Each new HWND needs its own DWM attribute, even when the owner's
        // change cache is already settled. Apply before the first show,
        // without any AppState borrow across the native call (ADR-0306).
        let _ = chrome::set_dark_mode(hwnd, dark);
        if modal {
            let _ = EnableWindow(parent, false);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
}

/// An editable SplitButton popup: an activatable borderless view, without
/// the select picker's lifetime-long mouse capture (ADR-0288).
///
/// # Safety
/// As apply.
unsafe fn open_popup(owner: HWND, root: NodeId, anchor: NodeId, serial: u64) {
    crate::win_util::register_class_once(
        &POPUP_CLASS,
        POPUP_CLASS_NAME,
        CS_DROPSHADOW,
        Some(view_wndproc),
    );
    // SAFETY: the state borrow ends before creating/showing a native window.
    let geometry = unsafe { state_mut::<AppState>(owner) }.and_then(|s| {
        if !s.doc.is_popup_instance(root, serial) {
            return None;
        }
        let (parent, anchor_rect, scale) = s.anchor_screen_rect(anchor);
        let work = crate::win_util::work_area_for(anchor_rect);
        let limits = Size::new(
            (work.right - work.left).max(1) as f32 / scale,
            (work.bottom - work.top).max(1) as f32 / scale,
        );
        let size = s
            .doc
            .view_content_size(&mut **s.measure.borrow_mut(), root, limits);
        let rtl = s
            .doc
            .computed_style(anchor)
            .is_some_and(|style| style.direction.is_rtl());
        let rect = rwg_engine::popup_placement(
            Rect::new(
                anchor_rect.left as f32,
                anchor_rect.top as f32,
                (anchor_rect.right - anchor_rect.left) as f32,
                (anchor_rect.bottom - anchor_rect.top) as f32,
            ),
            Size::new(size.w * scale, size.h * scale),
            Rect::new(
                work.left as f32,
                work.top as f32,
                (work.right - work.left) as f32,
                (work.bottom - work.top) as f32,
            ),
            rtl,
        );
        s.doc
            .set_view_size(root, Size::new(rect.w / scale, rect.h / scale));
        s.pump_and_present(owner);
        s.doc
            .is_popup_instance(root, serial)
            .then_some((parent, rect))
    });
    let Some((parent, rect)) = geometry else {
        // SAFETY: native creation has not begun; no other state borrow lives.
        if let Some(s) = unsafe { state_mut::<AppState>(owner) } {
            s.doc.popup_failed(root, serial);
            s.pump_and_present(owner);
        }
        return;
    };
    // SAFETY: native creation is outside any AppState borrow; WM_NCCREATE
    // takes the state box only when creation succeeds.
    unsafe {
        let raw = Box::into_raw(Box::new(ViewState {
            owner,
            root,
            parent,
            kind: Kind::Popup { serial },
            renderer: None,
            initial_pointer: None,
        }));
        let class = w0(POPUP_CLASS_NAME);
        let instance = GetModuleHandleW(None);
        let made = match instance {
            Ok(instance) => CreateWindowExW(
                WS_EX_TOOLWINDOW,
                PCWSTR(class.as_ptr()),
                PCWSTR::null(),
                WS_POPUP,
                rect.x.round() as i32,
                rect.y.round() as i32,
                rect.w.ceil() as i32,
                rect.h.ceil() as i32,
                Some(parent),
                None,
                Some(instance.into()),
                Some(raw as *const c_void),
            ),
            Err(error) => Err(error),
        };
        let Ok(hwnd) = made else {
            drop(Box::from_raw(raw));
            if let Some(s) = state_mut::<AppState>(owner) {
                s.doc.popup_failed(root, serial);
                s.pump_and_present(owner);
            }
            return;
        };
        // Use the compositor's small popup corners. CSS rounds the root's
        // border; the native surface must clip its outside corners as well.
        configure_popup_frame(hwnd, true);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(hwnd));
        if let Some(s) = state_mut::<AppState>(owner) {
            s.doc.popup_opened(root, serial);
            if let Some(v) = state_mut::<ViewState>(hwnd) {
                v.initial_pointer = keyboard_pointer(&s.doc, root);
            }
            s.pump_and_present(owner);
        }
    }
}

/// A `<select>`'s dropdown (ADR-0222): at least as wide as the `<select>`,
/// as tall as its rows within the room on its side, placed per the
/// window's `select_popup_placement` - below the box (above when there's
/// more room there), or with the selected row over it - inside the work
/// area. A list that scrolls starts at the selected row.
///
/// # Safety
/// As [`apply`].
unsafe fn open_picker(owner: HWND, root: NodeId, anchor: NodeId, serial: u64) {
    crate::win_util::register_class_once(
        &PICKER_CLASS,
        PICKER_CLASS_NAME,
        CS_DROPSHADOW,
        Some(view_wndproc),
    );
    // SAFETY: the owner's state is borrowed only until the window is made
    unsafe {
        let Some(s) = state_mut::<AppState>(owner) else {
            return;
        };
        if !s.doc.is_popup_instance(root, serial) {
            s.doc.popup_failed(root, serial);
            return;
        }
        let (parent, anchor_rect, scale) = s.anchor_screen_rect(anchor);
        let work = crate::win_util::work_area_for(anchor_rect);
        let (ww, wh) = (
            (work.right - work.left).max(1),
            (work.bottom - work.top).max(1),
        );
        let limits = Size::new(ww as f32 / scale, wh as f32 / scale);
        let size = s
            .doc
            .view_content_size(&mut **s.measure.borrow_mut(), root, limits);
        if !s.doc.is_popup_instance(root, serial) {
            s.doc.popup_failed(root, serial);
            s.pump_and_present(owner);
            return;
        }
        let anchor_w = (anchor_rect.right - anchor_rect.left).max(1);
        let w = ((size.w * scale).ceil() as i32).max(anchor_w).min(ww);
        // `+ 2`: a hair of headroom, so rounding never makes the list
        // think it overflows by a pixel
        let desired = (size.h * scale).ceil() as i32 + 2;
        let selected = s
            .doc
            .dom()
            .descendants_iter(root)
            .find(|&r| s.doc.dom().has_state(r, rwg_dom::StateKind::Checked));
        let row = selected.and_then(|r| s.doc.box_of(r));
        let (y, h, row_y) = match s.select_popup_placement {
            rwg_engine::SelectPopupPlacement::Adjacent => {
                let below = (work.bottom - anchor_rect.bottom).max(0);
                let above = (anchor_rect.top - work.top).max(0);
                let up = desired > below && above > below;
                let h = desired.min((if up { above } else { below }).max(20));
                let y = if up {
                    anchor_rect.top - h
                } else {
                    anchor_rect.bottom
                };
                (y, h, 0.0)
            }
            rwg_engine::SelectPopupPlacement::Centered => {
                // the selected row's middle on the box's middle, shifted to
                // stay inside the work area
                let row = row.unwrap_or(Rect::new(0.0, 0.0, size.w, 20.0));
                let row_top = (row.y * scale).round() as i32;
                let row_mid = row_top + (row.h * scale / 2.0).round() as i32;
                let ideal = (anchor_rect.top + anchor_rect.bottom) / 2 - row_mid;
                let h = desired.min(wh);
                let y = ideal.clamp(work.top, work.bottom - h);
                (y, h, (ideal - y + row_top) as f32 / scale)
            }
        };
        let x = anchor_rect
            .left
            .clamp(work.left, (work.right - w).max(work.left));
        // laid out at its window's size; a list that scrolls brings the
        // selected row where it's meant to be
        s.doc
            .set_view_size(root, Size::new(w as f32 / scale, h as f32 / scale));
        s.doc.pump(&mut **s.measure.borrow_mut());
        if !s.doc.is_popup_instance(root, serial) {
            s.doc.popup_failed(root, serial);
            s.pump_and_present(owner);
            return;
        }
        if let Some(at) = selected.and_then(|r| s.doc.viewport_rect_of(r)) {
            s.doc.scroll_by(root, 0.0, at.y - row_y);
        }

        let state = Box::new(ViewState {
            owner,
            root,
            parent,
            kind: Kind::Picker { serial },
            renderer: None,
            initial_pointer: keyboard_pointer(&s.doc, root),
        });
        let class = w0(PICKER_CLASS_NAME);
        let raw = Box::into_raw(state);
        let Ok(hinstance) = GetModuleHandleW(None) else {
            drop(Box::from_raw(raw));
            if let Some(s) = state_mut::<AppState>(owner) {
                s.doc.popup_failed(root, serial);
                s.pump_and_present(owner);
            }
            return;
        };
        let made = CreateWindowExW(
            // never activated: the `<select>` keeps the keyboard
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            Some(parent),
            None,
            Some(hinstance.into()),
            Some(raw as *const c_void),
        );
        let Ok(hwnd) = made else {
            drop(Box::from_raw(raw));
            if let Some(s) = state_mut::<AppState>(owner) {
                s.doc.popup_failed(root, serial);
                s.pump_and_present(owner);
            }
            return;
        };
        let open = state_mut::<AppState>(owner)
            .is_some_and(|s| s.views.iter().any(|e| e.input.hwnd == hwnd));
        if !open {
            return;
        }
        configure_popup_frame(hwnd, false);
        let _ = ShowWindow(hwnd, SW_SHOWNA);
        // every press, inside or out, comes here: one outside closes it
        let _ = SetCapture(hwnd);
        if let Some(s) = state_mut::<AppState>(owner) {
            s.doc.popup_opened(root, serial);
            s.pump_and_present(owner);
        }
    }
}

/// A hover tip (ADR-0223): its window as big as
/// [`crate::tooltip::fit_tip`] says, just below the pointer (above it
/// when there's no room below), inside the work area, owned by the window
/// the pointer is in.
///
/// # Safety
/// As [`apply`].
unsafe fn open_tip(owner: HWND, root: NodeId) {
    crate::win_util::register_class_once(
        &TIP_CLASS,
        TIP_CLASS_NAME,
        CS_DROPSHADOW,
        Some(view_wndproc),
    );
    // SAFETY: the owner's state is borrowed only until the window is made;
    // `cursor` and `pref` are live locals
    unsafe {
        let Some(s) = state_mut::<AppState>(owner) else {
            return;
        };
        let mut cursor = POINT::default();
        if GetCursorPos(&mut cursor).is_err() {
            return;
        }
        let window = s.pointer_window();
        let (parent, scale) = (window.hwnd, window.dpi_scale);
        let size = crate::tooltip::fit_tip(&mut s.doc, &mut **s.measure.borrow_mut(), root);
        let (w, h) = (
            (size.w * scale).ceil() as i32,
            (size.h * scale).ceil() as i32,
        );
        let gap = (crate::tooltip::CURSOR_GAP * scale).round() as i32;
        let work = crate::win_util::work_area_for(RECT {
            left: cursor.x,
            top: cursor.y,
            right: cursor.x + 1,
            bottom: cursor.y + 1,
        });
        let x = cursor.x.clamp(work.left, (work.right - w).max(work.left));
        let below = cursor.y + gap;
        let y = if below + h <= work.bottom {
            below
        } else {
            (cursor.y - h - 2).max(work.top)
        };

        let state = Box::new(ViewState {
            owner,
            root,
            parent,
            kind: Kind::Tip,
            renderer: None,
            initial_pointer: None,
        });
        let class = w0(TIP_CLASS_NAME);
        let raw = Box::into_raw(state);
        let Ok(hinstance) = GetModuleHandleW(None) else {
            drop(Box::from_raw(raw));
            return;
        };
        let made = CreateWindowExW(
            // never activated, never the mouse's target: the window under
            // it gets every message as if it weren't there
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
            PCWSTR(class.as_ptr()),
            PCWSTR::null(),
            WS_POPUP,
            x,
            y,
            w,
            h,
            Some(parent),
            None,
            Some(hinstance.into()),
            Some(raw as *const c_void),
        );
        let Ok(hwnd) = made else {
            drop(Box::from_raw(raw));
            return;
        };
        let open = state_mut::<AppState>(owner)
            .is_some_and(|s| s.views.iter().any(|e| e.input.hwnd == hwnd));
        if !open {
            return;
        }
        configure_popup_frame(hwnd, true);
        let _ = ShowWindow(hwnd, SW_SHOWNA);
    }
}

/// A dropdown's own messages (ADR-0222): never activated; a press or a
/// wheel outside it, or its capture taken, closes it. `Some` when handled.
///
/// # Safety
/// As the window procedure's: no borrow of the owner's state live.
unsafe fn picker_message(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    // SAFETY: plain Win32 queries on this live window, live out-params
    let outside = unsafe {
        match msg {
            WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                let (x, y) = crate::win_util::lparam_xy(lparam);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                x < rc.left || y < rc.top || x >= rc.right || y >= rc.bottom
            }
            // a wheel's point is on the screen
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let (x, y) = crate::win_util::lparam_xy(lparam);
                let mut rc = RECT::default();
                let _ = GetWindowRect(hwnd, &mut rc);
                x < rc.left || y < rc.top || x >= rc.right || y >= rc.bottom
            }
            WM_CAPTURECHANGED => HWND(lparam.0 as *mut c_void) != hwnd,
            _ => return None,
        }
    };
    let _ = wparam;
    outside.then_some(LRESULT(0))
}

/// # Safety
/// As [`apply`].
unsafe fn close(owner: HWND, root: NodeId) {
    // SAFETY: inherited from this function's host contract.
    unsafe {
        close_instance(owner, root, None);
    }
}

/// # Safety
/// As apply; a serial closes only that popup instance.
unsafe fn close_instance(owner: HWND, root: NodeId, serial: Option<u64>) {
    // SAFETY: the owner's state is borrowed only to take the entry
    let entry = unsafe { state_mut::<AppState>(owner) }.and_then(|s| {
        let at = s
            .views
            .iter()
            .position(|v| v.root == root && serial.is_none_or(|n| v.popup_serial == Some(n)))?;
        let mut entry = s.views.remove(at);
        // a tip it shows goes with it
        let hwnd = entry.input.hwnd;
        entry.input.tooltip.clear(hwnd, &mut s.doc);
        s.poll_view_requests();
        Some(entry)
    });
    let Some(entry) = entry else {
        // SAFETY: inherited owner HWND contract; no view entry was borrowed.
        let state = unsafe { state_mut::<AppState>(owner) };
        if let Some(serial) = serial
            && let Some(s) = state
        {
            s.doc.popup_closed(root, serial);
        }
        return;
    };
    let hwnd = entry.input.hwnd;
    // SAFETY: plain Win32 calls on live handles; no borrow live while they
    // re-enter. The window under it is enabled first, so it's what
    // activates next.
    unsafe {
        if let Some(w) = entry.disables {
            let _ = EnableWindow(w, true);
        }
        let _ = DestroyWindow(hwnd);
        if let Some(serial) = entry.popup_serial
            && let Some(s) = state_mut::<AppState>(owner)
        {
            s.doc.popup_closed(root, serial);
            s.pump_and_present(owner);
        }
    }
}

/// The view window's procedure: its size, DPI, paint and close here, its
/// input on the page's window's path.
unsafe extern "system" fn view_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    #[cfg(feature = "system-dialogs")]
    if let Some(result) = crate::system_dialogs::intercept(hwnd, msg, wparam, lparam) {
        return result;
    }
    // SAFETY: called by the system with a valid HWND and that message's
    // parameters; the view's state behind GWLP_USERDATA and the owner's
    // follow `win_util`'s contract, each borrowed once per invocation and
    // never across a call that re-enters either procedure
    unsafe {
        // on the stack as its owner, whose state it uses (ADR-0214)
        let owner = state_mut::<ViewState>(hwnd).map_or(hwnd, |v| v.owner);
        let busy = crate::platform::enter(owner);
        if msg == WM_ACTIVATE && busy.defer_activation(hwnd, wparam, lparam) {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        if msg == WM_NCCREATE {
            attach_state(hwnd, lparam);
            if let Some(v) = state_mut::<ViewState>(hwnd)
                && let Some(s) = state_mut::<AppState>(v.owner)
            {
                let dpi = GetDpiForWindow(hwnd).max(96) as f32 / 96.0;
                s.views.push(ViewEntry {
                    root: v.root,
                    popup_serial: match v.kind {
                        Kind::Popup { serial } | Kind::Picker { serial } => Some(serial),
                        _ => None,
                    },
                    disables: (v.kind == Kind::Dialog { modal: true }).then_some(v.parent),
                    input: super::input::Input::new(hwnd, Some(v.root), dpi),
                    // set up before any `WM_GETOBJECT` (ADR-0211)
                    #[cfg(feature = "a11y")]
                    a11y: crate::a11y::A11y::new(hwnd, v.owner, Some(v.root)),
                });
            }
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        }
        let Some(v) = state_mut::<ViewState>(hwnd) else {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };
        if msg == WM_DESTROY {
            #[cfg(feature = "system-dialogs")]
            crate::system_dialogs::forget(hwnd);
            // gone with its owner, or closed (then already off the list)
            if let Some(s) = state_mut::<AppState>(v.owner)
                && let Some(at) = s.views.iter().position(|e| e.input.hwnd == hwnd)
            {
                let mut entry = s.views.remove(at);
                entry.input.tooltip.clear(hwnd, &mut s.doc);
                if let Some(serial) = entry.popup_serial {
                    s.doc.popup_failed(entry.root, serial);
                    s.doc.popup_closed(entry.root, serial);
                }
                s.poll_view_requests();
            }
            drop(take_state::<ViewState>(hwnd));
            busy.destroyed(hwnd);
            return LRESULT(0);
        }
        // a tip is never the mouse's target, never activated
        if v.kind == Kind::Tip {
            match msg {
                WM_NCHITTEST => return LRESULT(HTTRANSPARENT as isize),
                WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
                _ => {}
            }
        }
        let owner = v.owner;
        let Some(s) = state_mut::<AppState>(owner) else {
            return DefWindowProcW(hwnd, msg, wparam, lparam);
        };
        let root = v.root;
        if msg == WM_MOUSEMOVE
            && let Some(initial) = v.initial_pointer
        {
            let (x, y) = crate::win_util::lparam_xy(lparam);
            let mut at = POINT { x, y };
            if ClientToScreen(hwnd, &mut at).as_bool() && at.x == initial.x && at.y == initial.y {
                return LRESULT(0);
            }
            v.initial_pointer = None;
        }
        // UI Automation asks for the view's tree (ADR-0211); the answer
        // becomes an `LRESULT` after the last use of either state, as in
        // the page's window
        #[cfg(feature = "a11y")]
        if msg == WM_GETOBJECT {
            let at = s.views.iter().position(|e| e.input.hwnd == hwnd);
            let answer = at.and_then(|i| {
                let e = &mut s.views[i];
                e.a11y.get_object(&s.doc, e.input.dpi_scale, wparam, lparam)
            });
            return match answer {
                Some(a) => a.into(),
                None => DefWindowProcW(hwnd, msg, wparam, lparam),
            };
        }
        #[cfg(feature = "a11y")]
        if matches!(msg, WM_SETFOCUS | WM_KILLFOCUS)
            && let Some(e) = s.views.iter_mut().find(|e| e.input.hwnd == hwnd)
            && let Some(events) = e.a11y.window_focus(msg == WM_SETFOCUS)
        {
            s.deferred.push_back(Deferred::A11yEvents(events));
        }
        // a dropdown: a press outside it and the like close it
        if matches!(v.kind, Kind::Picker { .. })
            && let Some(answer) = picker_message(hwnd, msg, wparam, lparam)
        {
            if msg != WM_MOUSEACTIVATE
                && matches!(v.kind, Kind::Picker { serial } if s.doc.is_popup_instance(root, serial))
            {
                if msg == WM_CAPTURECHANGED {
                    s.doc.close_select_picker();
                    let next = HWND(lparam.0 as *mut c_void);
                    if !next.is_invalid() && !s.knows(next) {
                        s.doc.close_popups();
                    }
                } else {
                    let mut point = POINT::default();
                    let _ = GetCursorPos(&mut point);
                    let hit = windows::Win32::UI::WindowsAndMessaging::WindowFromPoint(point);
                    let target = s.views.iter().find(|v| v.input.hwnd == hit).map(|v| v.root);
                    s.doc.popup_outside(target);
                }
                s.pump_and_present(owner);
                run_deferred(owner);
            }
            return answer;
        }
        let mut resize_to: Option<RECT> = None;
        let result = match msg {
            WM_ERASEBKGND => LRESULT(1),
            windows::Win32::UI::WindowsAndMessaging::WM_MOVE
                if matches!(v.kind, Kind::Dialog { .. }) =>
            {
                if s.doc.popup().is_some() || s.doc.select_picker().is_some() {
                    s.doc.close_popups();
                    s.pump_and_present(owner);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            WM_SIZE => {
                if matches!(v.kind, Kind::Dialog { .. })
                    && (s.doc.popup().is_some() || s.doc.select_picker().is_some())
                {
                    s.doc.close_popups();
                }
                let dpi = s.input(hwnd).dpi_scale;
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let size = Size::new(
                    (rc.right - rc.left) as f32 / dpi,
                    (rc.bottom - rc.top) as f32 / dpi,
                );
                if size.w >= 1.0 && size.h >= 1.0 {
                    if matches!(v.kind, Kind::Dialog { .. }) {
                        s.doc.set_view_size(root, size);
                    } else {
                        s.doc.set_view_surface_size(root, size);
                    }
                    if let Some(r) = v.renderer.as_mut()
                        && r.resize(size, dpi).is_err()
                    {
                        v.renderer = None;
                    }
                    s.pump_and_present(owner);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
                LRESULT(0)
            }
            WM_DPICHANGED => {
                // the WM_SIZE the move sends lays it out at the new scale
                s.input(hwnd).dpi_scale = ((wparam.0 & 0xFFFF) as u32).max(96) as f32 / 96.0;
                v.renderer = None;
                resize_to = Some(*(lparam.0 as *const RECT));
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let _hdc = BeginPaint(hwnd, &mut ps);
                s.pump_and_present(owner);
                paint(hwnd, v, s);
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_ACTIVATE | WM_APP_ACTIVATION => {
                s.activated(hwnd, wparam, lparam);
                if msg == WM_ACTIVATE {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                } else {
                    LRESULT(0)
                }
            }
            WM_CLOSE => {
                // the close button, Alt+F4: like Esc, `cancel` then close
                if matches!(v.kind, Kind::Popup { .. }) {
                    s.doc.close_popup(root);
                } else {
                    s.doc.view_close_requested(root);
                }
                s.pump_and_present(owner);
                LRESULT(0)
            }
            // the pointer, keys, the IME, tips: as in the page's window
            _ => super::input::on_input(s, hwnd, msg, wparam, lparam)
                .unwrap_or_else(|| DefWindowProcW(hwnd, msg, wparam, lparam)),
        };
        // no borrow of either state from here on
        if let Some(rc) = resize_to {
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOP),
                rc.left,
                rc.top,
                rc.right - rc.left,
                rc.bottom - rc.top,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        run_deferred(owner);
        result
    }
}

/// Draw the view's display list into its window, the renderer made on
/// first use; a lost device drops it for the next paint.
fn paint(hwnd: HWND, v: &mut ViewState, s: &mut AppState) {
    let dpi = s.input(hwnd).dpi_scale;
    let Some(list) = s.doc.view_display_list(v.root) else {
        return;
    };
    if v.renderer.is_none() {
        let mut rc = RECT::default();
        // SAFETY: plain Win32 query on this live window, a live out-param
        unsafe {
            let _ = GetClientRect(hwnd, &mut rc);
        }
        let size = Size::new(
            (rc.right - rc.left) as f32 / dpi,
            (rc.bottom - rc.top) as f32 / dpi,
        );
        v.renderer = Renderer::new(
            hwnd,
            size,
            dpi,
            s.doc.diagnostics(),
            #[cfg(feature = "vsync")]
            (s.clock.pacing == rwg_engine::FramePacing::Uncapped),
        )
        .ok();
    }
    let Some(r) = v.renderer.as_mut() else { return };
    let background = if !matches!(v.kind, Kind::Dialog { .. }) {
        s.doc
            .computed_style(v.root)
            .map_or(s.doc.background(), |style| style.background_color)
    } else {
        s.doc.background()
    };
    if let Err(e) = r.render(Some(background), list, None, None, None)
        && is_recreate_target(&e)
    {
        v.renderer = None;
        // SAFETY: plain Win32 call on this live window; nothing re-enters
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}
