//! Input for every window of the page's document: the page's own and each
//! view's (ADR-0188). One path for all of them - the pointer, the wheel,
//! scrollbar drags, keys, characters, the IME, hover tips, the cursor -
//! so a dialog in a window of its own works as the page's window does.
//! What differs per window is in [`Input`]; the document, the IME state
//! and the cursor are shared.

use super::*;
use rwg_dom::NodeId;
use windows::Win32::UI::WindowsAndMessaging::{WM_MOUSEFIRST, WM_RBUTTONDOWN, WM_RBUTTONUP};

/// What one window keeps for its input.
pub(super) struct Input {
    pub(super) hwnd: HWND,
    /// the view it shows, `None` for the page's window
    pub(super) view: Option<NodeId>,
    pub(super) dpi_scale: f32,
    /// last known cursor position, engine px (for re-hover after scroll)
    pub(super) mouse: Point,
    /// active scrollbar-thumb drag: (part, grab offset along axis)
    pub(super) sb_drag: Option<(rwg_engine::ScrollbarPart, f32)>,
    /// a `TrackMouseEvent(TME_LEAVE)` request is armed (so `WM_MOUSELEAVE`
    /// will fire when the cursor exits the client area). Consumed on each
    /// leave.
    pub(super) mouse_tracked: bool,
    /// hover tips (ADR-0060): show delay, region tracking, the tip it
    /// shows (a view of the document, ADR-0223)
    pub(super) tooltip: crate::tooltip::TooltipController,
}

impl Input {
    pub(super) fn new(hwnd: HWND, view: Option<NodeId>, dpi_scale: f32) -> Self {
        Input {
            hwnd,
            view,
            dpi_scale,
            mouse: Point::ZERO,
            sb_drag: None,
            mouse_tracked: false,
            tooltip: Default::default(),
        }
    }

    fn at(&self, x: i32, y: i32) -> Point {
        Point::new(x as f32 / self.dpi_scale, y as f32 / self.dpi_scale)
    }
}

/// `hwnd`'s [`Input`] among the page's and the views' (the page's if it's
/// none of them), over disjoint field borrows.
fn input_in<'a>(
    main: &'a mut Input,
    views: &'a mut [view_window::ViewEntry],
    hwnd: HWND,
) -> &'a mut Input {
    match views.iter_mut().find(|v| v.input.hwnd == hwnd) {
        Some(v) => &mut v.input,
        None => main,
    }
}

impl AppState {
    /// `hwnd`'s input state (the page's window if it's no view's).
    pub(super) fn input(&mut self, hwnd: HWND) -> &mut Input {
        input_in(&mut self.main, &mut self.views, hwnd)
    }

    /// `hwnd` is one of this document's windows.
    pub(super) fn knows(&self, hwnd: HWND) -> bool {
        self.main.hwnd == hwnd || self.views.iter().any(|v| v.input.hwnd == hwnd)
    }

    /// The window `n` shows in: its view's, else the page's.
    pub(super) fn window_of(&self, n: Option<NodeId>) -> &Input {
        n.and_then(|n| self.doc.view_of(n))
            .and_then(|v| self.views.iter().find(|e| e.root == v))
            .map_or(&self.main, |e| &e.input)
    }

    /// The window the pointer is in now.
    pub(super) fn pointer_window(&self) -> &Input {
        let v = self.doc.pointer_view();
        self.views
            .iter()
            .find(|e| Some(e.root) == v)
            .map_or(&self.main, |e| &e.input)
    }

    /// Re-evaluate the hover tip after a pointer move (ADR-0060).
    pub(super) fn sync_tooltip(&mut self, hwnd: HWND) {
        let input = input_in(&mut self.main, &mut self.views, hwnd);
        input.tooltip.update(hwnd, &mut self.doc);
        self.poll_view_requests();
    }

    /// A click or a key in `hwnd`: its tip hides and stays
    /// hidden until the pointer reaches another one (ADR-0060).
    pub(super) fn dismiss_tip(&mut self, hwnd: HWND) {
        let input = input_in(&mut self.main, &mut self.views, hwnd);
        input.tooltip.dismiss(hwnd, &mut self.doc);
        self.poll_view_requests();
    }

    /// The pointer left `hwnd`, or it went inactive: its tip hides and is
    /// forgotten.
    pub(super) fn clear_tip(&mut self, hwnd: HWND) {
        let input = input_in(&mut self.main, &mut self.views, hwnd);
        input.tooltip.clear(hwnd, &mut self.doc);
        self.poll_view_requests();
    }

    /// Ask Windows to post one `WM_MOUSELEAVE` when the cursor next exits
    /// `hwnd`'s client area. The request is consumed by that message, so
    /// this is called on every `WM_MOUSEMOVE` while unarmed. Without it
    /// `WM_MOUSELEAVE` never fires and `:hover` can stick after the cursor
    /// leaves the window.
    fn arm_mouse_leave(&mut self, hwnd: HWND) {
        let input = self.input(hwnd);
        if input.mouse_tracked {
            return;
        }
        let mut tme = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: hwnd,
            dwHoverTime: 0,
        };
        // SAFETY: `tme` is a live, initialised TRACKMOUSEEVENT with `cbSize` set
        if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
            input.mouse_tracked = true;
        }
    }

    /// External loss of capture / mode cancel (`WM_CAPTURECHANGED` /
    /// `WM_CANCELMODE`): end `hwnd`'s scrollbar drag and drop engine pointer
    /// capture without waiting for a button-up that may never come.
    fn cancel_capture(&mut self, hwnd: HWND) {
        #[cfg(feature = "system-drag-drop")]
        if self.engine_capture == Some(hwnd) {
            self.doc.cancel_drag_press();
        }
        if self.input(hwnd).sb_drag.take().is_some() {
            self.doc.scrollbar_drag_end();
        }
        if self.engine_capture == Some(hwnd) {
            self.engine_capture = None;
        }
        if let Some(pc) = self.doc.pointer_capture_element() {
            self.doc.release_pointer_capture(pc);
        }
    }

    /// The engine's pointer capture (an element dragging: a text selection,
    /// a splitter, a log view's thumb) held as Windows' mouse capture too,
    /// so the drag follows the pointer outside the window and sees the
    /// button released there (ADR-0262). Queued: taking and releasing it
    /// send `WM_CAPTURECHANGED` (ADR-0067).
    fn sync_os_capture(&mut self, hwnd: HWND) {
        let wants = self.doc.pointer_capture_element().is_some();
        match (wants, self.engine_capture) {
            (true, None) => {
                self.engine_capture = Some(hwnd);
                self.deferred.push_back(Deferred::Capture(Some(hwnd)));
            }
            (false, Some(_)) => {
                self.engine_capture = None;
                self.deferred.push_back(Deferred::Capture(None));
            }
            _ => {}
        }
    }

    /// A window of this document was activated or deactivated: the
    /// document is active while any of its windows is. Going from one of
    /// them to another changes nothing.
    pub(super) fn activated(&mut self, hwnd: HWND, wparam: WPARAM, lparam: LPARAM) {
        let active = (wparam.0 & 0xFFFF) as u32 != WA_INACTIVE;
        if !active {
            self.clear_tip(hwnd);
            if self.knows(HWND(lparam.0 as *mut c_void)) {
                return;
            }
        }
        // a `<select>`'s dropdown closes with its window's activation
        // (ADR-0222)
        let closed = !active && (self.doc.select_picker().is_some() || self.doc.popup().is_some());
        if closed {
            self.doc.close_popups();
        }
        if self.doc.set_window_active(active) | closed {
            let owner = self.main.hwnd;
            self.pump_and_present(owner);
        }
    }

    /// After a key, a wheel or a drag: content may have moved under a
    /// pointer that didn't - re-hover where it is.
    fn rehover(&mut self) {
        let p = self.pointer_window().mouse;
        if self.doc.pointer_moved(p, mods_now(), buttons_now()) {
            let owner = self.main.hwnd;
            self.pump_and_present(owner);
        }
        self.sync_cursor();
    }
}

/// Handle `msg` if it's input, for whichever of the document's windows
/// `hwnd` is; `None` for anything else (the window's own procedure takes
/// it).
///
/// # Safety
/// From a window procedure: `hwnd` live, `lparam` per `msg`, `state` the
/// page's window's, borrowed once.
pub(super) unsafe fn on_input(
    state: &mut AppState,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    // SAFETY: as this function's contract
    let result = unsafe { input_message(state, hwnd, msg, wparam, lparam) };
    // a press may have set the engine's pointer capture, a release ended it
    if result.is_some() && (WM_MOUSEFIRST..=WM_MOUSEHWHEEL).contains(&msg) {
        state.sync_os_capture(hwnd);
    }
    result
}

/// [`on_input`]'s message, handled.
///
/// # Safety
/// As [`on_input`].
unsafe fn input_message(
    state: &mut AppState,
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> Option<LRESULT> {
    if !state.knows(hwnd) {
        return None;
    }
    let owner = state.main.hwnd;
    // the pointer events below come from this window (ADR-0188)
    if (WM_MOUSEFIRST..=WM_MOUSEHWHEEL).contains(&msg) {
        let view = state.input(hwnd).view;
        state.doc.set_pointer_view(view);
    }
    // SAFETY: as the function's contract: Win32 calls on the live `hwnd`,
    // `lparam` read per `msg`
    unsafe {
        Some(match msg {
            WM_SETCURSOR => {
                // LOWORD(lparam) is the hit-test code: only the client area.
                // This message is `SendMessage`d by the OS: no engine calls.
                if (lparam.0 & 0xFFFF) as u32 != HTCLIENT {
                    return None;
                }
                let icon = os_cursor(state.cursor).or_else(|| LoadCursorW(None, IDC_ARROW).ok());
                let _ = SetCursor(icon);
                LRESULT(1)
            }
            // the vertical wheel, and the horizontal one: a tilted wheel
            // or a touchpad's sideways swipe (ADR-0120)
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let raw = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16;
                let delta = raw as f32 / 120.0;
                // WM_MOUSEWHEEL point is in *screen* coords
                let (sx, sy) = lparam_xy(lparam);
                let mut pt = POINT { x: sx, y: sy };
                let _ = ScreenToClient(hwnd, &mut pt);
                state.arm_mouse_leave(hwnd);
                let input = input_in(&mut state.main, &mut state.views, hwnd);
                input.tooltip.wheel(hwnd, &mut state.doc);
                let p = input.at(pt.x, pt.y);
                input.mouse = p;
                state.poll_view_requests();
                // 48 engine px per notch; a vertical wheel turned forward
                // scrolls up, a horizontal one pushed right scrolls right
                let (dx, dy) = if msg == WM_MOUSEHWHEEL {
                    (delta * 48.0, 0.0)
                } else {
                    (0.0, -delta * 48.0)
                };
                // whole notches are a mouse wheel: smooth (ADR-0111); a
                // touchpad's finer steps apply as they come
                let pump = if raw % 120 == 0 {
                    state.doc.wheel_notched(p, dx, dy, mods_now())
                } else {
                    state.doc.wheel(p, dx, dy, mods_now())
                };
                if pump {
                    state.pump_and_present(owner);
                    // content moved under a stationary cursor -> recheck :hover
                    state.rehover();
                }
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                state.dismiss_tip(hwnd);
                let vk = (wparam.0 & 0xFFFF) as u16;
                let (key, code) = keyboard::translate(vk, lparam);
                let repeat = (lparam.0 >> 30) & 1 == 1;
                let pump = state.doc.key_down(key, code, mods_now(), repeat);
                // a cancelled keydown doesn't type (its `WM_CHAR` follows)
                state.ime.key_down_done(&state.doc);
                if pump {
                    state.pump_and_present(owner);
                    state.rehover();
                }
                // a plain key is consumed; `WM_SYSKEYDOWN` (Alt held / F10)
                // must still reach `DefWindowProc` so Alt+F4, the Alt+Space
                // menu, etc. keep working.
                if msg == WM_SYSKEYDOWN {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                } else {
                    LRESULT(0)
                }
            }
            // text (ADR-0083): a typed character, one UTF-16 unit at a time -
            // `Ime` pairs surrogates and drops control characters
            WM_CHAR => {
                if state
                    .ime
                    .on_char(&mut state.doc, (wparam.0 & 0xFFFF) as u16)
                {
                    state.pump_and_present(owner);
                }
                LRESULT(0)
            }
            // the IME's own composition window would duplicate the text
            // drawn inline; its candidate window stays
            WM_IME_SETCONTEXT => {
                let lp = LPARAM(
                    lparam.0
                        & !(windows::Win32::UI::Input::Ime::ISC_SHOWUICOMPOSITIONWINDOW as isize),
                );
                DefWindowProcW(hwnd, msg, wparam, lp)
            }
            // handled, not passed on: `DefWindowProc` would open the IME's
            // default composition window and send `WM_IME_CHAR`s
            WM_IME_STARTCOMPOSITION => {
                if state.ime.start(&mut state.doc) {
                    state.pump_and_present(owner);
                }
                LRESULT(0)
            }
            WM_IME_COMPOSITION => {
                if state.ime.composition(hwnd, &mut state.doc, lparam) {
                    state.pump_and_present(owner);
                }
                LRESULT(0)
            }
            WM_IME_ENDCOMPOSITION => {
                if state.ime.end(&mut state.doc) {
                    state.pump_and_present(owner);
                }
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
            // Alt+key's character: the engine took the key as an access key
            // (ADR-0133); `DefWindowProc` would beep for a mnemonic no menu
            // has
            WM_SYSCHAR if state.doc.last_key_default_prevented() => LRESULT(0),
            WM_KEYUP | WM_SYSKEYUP => {
                let vk = (wparam.0 & 0xFFFF) as u16;
                let (key, code) = keyboard::translate(vk, lparam);
                if state.doc.key_up(key, code, mods_now()) {
                    state.pump_and_present(owner);
                }
                if msg == WM_SYSKEYUP {
                    DefWindowProcW(hwnd, msg, wparam, lparam)
                } else {
                    LRESULT(0)
                }
            }
            WM_CAPTURECHANGED | WM_CANCELMODE => {
                state.cancel_capture(hwnd);
                state.pump_and_present(owner);
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let (x, y) = lparam_xy(lparam);
                let input = state.input(hwnd);
                let p = input.at(x, y);
                input.mouse = p;
                state.arm_mouse_leave(hwnd);

                // dragging a scrollbar thumb?
                if let Some((part, grab)) = state.input(hwnd).sb_drag {
                    state.dismiss_tip(hwnd);
                    let along = if part.axis == rwg_engine::SbAxis::Y {
                        p.y
                    } else {
                        p.x
                    };
                    state.doc.scrollbar_drag_to(part, along - grab);
                    state.doc.pointer_moved(p, mods_now(), buttons_now());
                    state.pump_and_present(owner);
                    return Some(LRESULT(0));
                }

                let buttons = buttons_now();
                #[cfg(feature = "system-drag-drop")]
                if buttons & rwg_engine::events::buttons::LEFT != 0
                    && let Some(window) = crate::drag_drop::source::owner(owner)
                {
                    let threshold = crate::drag_drop::source::threshold(hwnd);
                    let (changed, request) =
                        state
                            .doc
                            .drag_pointer_moved(window, p, mods_now(), buttons, threshold);
                    if changed {
                        state.pump_and_present(owner);
                    }
                    if let Some(request) = request {
                        state.dismiss_tip(hwnd);
                        crate::drag_drop::source::schedule(owner, window, request);
                    } else {
                        state.sync_cursor();
                        state.sync_tooltip(hwnd);
                    }
                    return Some(LRESULT(0));
                }
                if state.doc.pointer_moved(p, mods_now(), buttons) {
                    state.pump_and_present(owner);
                }
                state.sync_cursor();
                state.sync_tooltip(hwnd);
                LRESULT(0)
            }
            WM_MOUSELEAVE => {
                let input = state.input(hwnd);
                input.mouse_tracked = false; // request consumed; re-arm on next move
                // not if the pointer is in another of the document's windows
                // already: its move came first
                let view = input.view;
                state.clear_tip(hwnd);
                if state.doc.pointer_view() == view {
                    state.cursor = rwg_engine::CursorIcon::Default;
                    if state.doc.pointer_left() {
                        state.pump_and_present(owner);
                    }
                }
                LRESULT(0)
            }
            WM_RBUTTONDOWN | WM_RBUTTONUP => {
                let (x, y) = lparam_xy(lparam);
                state.dismiss_tip(hwnd);
                let input = state.input(hwnd);
                let p = input.at(x, y);
                input.mouse = p;
                // Right clicks use the same view and DPI conversion as left
                // clicks, but must not start a scrollbar drag or page its track.
                let changed = if msg == WM_RBUTTONDOWN {
                    state
                        .doc
                        .pointer_down(p, rwg_engine::MouseButton::Right, mods_now())
                } else {
                    state
                        .doc
                        .pointer_up(p, rwg_engine::MouseButton::Right, mods_now())
                };
                if changed {
                    state.pump_and_present(owner);
                }
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lparam);
                state.dismiss_tip(hwnd);
                let input = state.input(hwnd);
                let p = input.at(x, y);
                input.mouse = p;

                // scrollbar interaction takes priority over element hit-testing
                if let Some(part) = state.doc.scrollbar_at(p) {
                    if part.on_thumb {
                        let along = if part.axis == rwg_engine::SbAxis::Y {
                            p.y
                        } else {
                            p.x
                        };
                        state.input(hwnd).sb_drag = Some((part, along - part.thumb_start));
                        let _ = SetCapture(hwnd);
                        if state.doc.scrollbar_drag_start(part, p) {
                            state.pump_and_present(owner);
                        }
                        state.sync_cursor();
                    } else {
                        // track click -> page in the direction of the click
                        let mut rc = RECT::default();
                        let _ = GetClientRect(hwnd, &mut rc);
                        let dpi = state.input(hwnd).dpi_scale;
                        let step = if part.axis == rwg_engine::SbAxis::Y {
                            (rc.bottom - rc.top) as f32
                        } else {
                            (rc.right - rc.left) as f32
                        } / dpi
                            * 0.9;
                        let (dx, dy) = if part.axis == rwg_engine::SbAxis::Y {
                            (0.0, if p.y < part.thumb_start { -step } else { step })
                        } else {
                            (if p.x < part.thumb_start { -step } else { step }, 0.0)
                        };
                        state.doc.scroll_by(part.node, dx, dy);
                        state.pump_and_present(owner);
                        state.doc.pointer_moved(p, mods_now(), buttons_now());
                        state.pump_and_present(owner);
                        state.sync_cursor();
                    }
                    return Some(LRESULT(0));
                }

                if state
                    .doc
                    .pointer_down(p, rwg_engine::MouseButton::Left, mods_now())
                {
                    state.pump_and_present(owner);
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let (x, y) = lparam_xy(lparam);
                let p = state.input(hwnd).at(x, y);
                if state.input(hwnd).sb_drag.take().is_some() {
                    state.input(hwnd).mouse = p;
                    let _ = ReleaseCapture();
                    if state.doc.scrollbar_drag_end_at(p) {
                        state.pump_and_present(owner);
                    }
                    state.sync_cursor();
                    return Some(LRESULT(0));
                }
                if state
                    .doc
                    .pointer_up(p, rwg_engine::MouseButton::Left, mods_now())
                {
                    state.pump_and_present(owner);
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == crate::tooltip::TOOLTIP_SHOW_TIMER => {
                let input = input_in(&mut state.main, &mut state.views, hwnd);
                if input.view == state.doc.pointer_view() {
                    input.tooltip.on_show_timer(hwnd, &mut state.doc);
                } else {
                    input.tooltip.clear(hwnd, &mut state.doc);
                }
                state.poll_view_requests();
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == crate::tooltip::TOOLTIP_HIDE_TIMER => {
                let input = input_in(&mut state.main, &mut state.views, hwnd);
                input.tooltip.on_hide_timer(hwnd, &mut state.doc);
                state.poll_view_requests();
                LRESULT(0)
            }
            _ => return None,
        })
    }
}
