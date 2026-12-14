//! Plumbing shared by rwg-win's windows - the page's window and its views'
//! ([`crate::window`]): UTF-16 strings, message parameter decoding, the
//! "boxed state behind `GWLP_USERDATA`" ownership dance, the work area a
//! popup stays in.

use std::sync::Once;

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CREATESTRUCTW, GWLP_USERDATA, GetWindowLongPtrW, RegisterClassW, SetWindowLongPtrW,
    WNDCLASS_STYLES, WNDCLASSW, WNDPROC,
};
use windows::core::PCWSTR;

/// `s` as a NUL-terminated UTF-16 string, for a `PCWSTR`.
pub(crate) fn w0(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// A mouse message's client coordinates (`GET_X_LPARAM` / `GET_Y_LPARAM`:
/// signed - negative off the left/top edge, e.g. under capture).
pub(crate) fn lparam_xy(lp: LPARAM) -> (i32, i32) {
    let x = (lp.0 & 0xFFFF) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

/// Register the window class `name` the first time `once` runs; later calls
/// are free. A failure (no module handle) leaves the class unregistered and
/// the caller's `CreateWindowExW` fails cleanly.
pub(crate) fn register_class_once(
    once: &'static Once,
    name: &str,
    style: WNDCLASS_STYLES,
    wndproc: WNDPROC,
) {
    once.call_once(|| {
        // SAFETY: plain FFI call: valid arguments, no pointers kept past the call
        let Ok(hinstance) = (unsafe { GetModuleHandleW(None) }) else {
            return;
        };
        let class_name = w0(name);
        let wc = WNDCLASSW {
            style,
            lpfnWndProc: wndproc,
            hInstance: hinstance.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        // SAFETY: `wc` and the class name it points to outlive the call;
        // the system copies both.
        unsafe { RegisterClassW(&wc) };
    });
}

// --- per-window state behind `GWLP_USERDATA` -------------------------------
//
// Every rwg-win window owns one heap state: `Box::into_raw` is passed to
// `CreateWindowExW` as `lpCreateParams`, [`attach_state`] stores it in
// `GWLP_USERDATA` on the first message that carries it, [`state_mut`]
// borrows it in the window procedure, and [`take_state`] clears the slot and
// reclaims the box on `WM_DESTROY`. If `CreateWindowExW` fails before
// `attach_state` ran, the caller still owns the raw pointer and frees it.

/// Store `WM_NCCREATE` / `WM_CREATE`'s `lpCreateParams` in `GWLP_USERDATA`.
///
/// # Safety
///
/// `lparam` must be the `LPARAM` of a `WM_NCCREATE` or `WM_CREATE` message
/// sent to `hwnd` (it points at a live `CREATESTRUCTW`).
pub(crate) unsafe fn attach_state(hwnd: HWND, lparam: LPARAM) {
    // SAFETY: the caller guarantees `lparam` is that message's CREATESTRUCTW
    unsafe {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
    }
}

/// The window's state, or `None` before [`attach_state`] / after
/// [`take_state`].
///
/// # Safety
///
/// `hwnd`'s `GWLP_USERDATA` must be empty or hold a `Box<T>` pointer stored
/// by [`attach_state`] (created with `T`), and no other reference to that
/// state may be live for `'a` - in practice: one borrow per window
/// procedure invocation, not held across a call that can re-enter it
/// (a nested message loop, `DestroyWindow`).
pub(crate) unsafe fn state_mut<'a, T>(hwnd: HWND) -> Option<&'a mut T> {
    // SAFETY: per the contract above, the pointer is null or a live `Box<T>`
    // that nothing else borrows
    unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut T).as_mut() }
}

/// Clear `GWLP_USERDATA` and hand back ownership of the state (`WM_DESTROY`).
/// Any later message finds no state and falls through to `DefWindowProcW`.
///
/// # Safety
///
/// Same contract as [`state_mut`]; no borrow of the state may outlive this
/// call.
pub(crate) unsafe fn take_state<T>(hwnd: HWND) -> Option<Box<T>> {
    // SAFETY: per the contract, the pointer is null or a `Box<T>` leaked by
    // the window's creator and borrowed by no one; the slot is cleared first,
    // so the box can't be reclaimed twice
    unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut T;
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        (!ptr.is_null()).then(|| Box::from_raw(ptr))
    }
}

// --- secondary document windows --------------------------------------------

/// The work area of the monitor `rect` (screen px) is on: where a popup
/// (a `<select>`'s dropdown, a tip) must stay, the taskbar left clear.
pub(crate) fn work_area_for(
    rect: windows::Win32::Foundation::RECT,
) -> windows::Win32::Foundation::RECT {
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromRect,
    };
    // SAFETY: `rect` and `mi` are live locals; `cbSize` is set as
    // GetMonitorInfoW requires
    unsafe {
        let hmon = MonitorFromRect(&rect, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            windows::Win32::Foundation::RECT {
                left: 0,
                top: 0,
                right: 1920,
                bottom: 1080,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lparam_xy_is_signed() {
        let lp = LPARAM(((-5i16 as u16 as isize) << 16) | (-3i16 as u16 as isize));
        assert_eq!(lparam_xy(lp), (-3, -5));
        assert_eq!(lparam_xy(LPARAM((40 << 16) | 12)), (12, 40));
    }
}
