//! X11 window-manager properties. Geometry in X events can be relative to
//! a reparenting frame. Translate the client origin back to the root.
use crate::surface::Connection;
use rwg_engine::{CursorIcon, PendingChromeCommand, Window};
use std::ffi::CStr;
use x11_dl::xlib as x;

impl Connection {
    pub fn frame_extents(&self, id: x::Window) -> [i32; 4] {
        let v = self.read32(id, self.atom(c"_NET_FRAME_EXTENTS"), x::XA_CARDINAL);
        std::array::from_fn(|i| v.get(i).copied().unwrap_or(0) as i32)
    }

    pub fn activate(&self, id: x::Window) {
        if self
            .read32(
                self.root(),
                self.atom(c"_NET_SUPPORTING_WM_CHECK"),
                x::XA_WINDOW,
            )
            .is_empty()
        {
            // Bare X servers have no window manager to honor _NET_ACTIVE_WINDOW.
            // SAFETY: target is an owned window, focus only after mapping.
            unsafe {
                let mut a = std::mem::zeroed();
                if (self.x.XGetWindowAttributes)(self.d, id, &mut a) != 0
                    && a.map_state == x::IsViewable
                {
                    (self.x.XSetInputFocus)(self.d, id, x::RevertToParent, x::CurrentTime);
                }
            }
        } else {
            self.message(self.root(), id, c"_NET_ACTIVE_WINDOW", [1, 0, 0, 0, 0]);
        }
    }

    pub fn map_toplevel(&self, win: x::Window, position: (i32, i32)) {
        let (x, d) = (&self.x, self.d);
        let mask = x::ExposureMask
            | x::PropertyChangeMask
            | x::StructureNotifyMask
            | x::PointerMotionMask
            | x::ButtonPressMask
            | x::ButtonReleaseMask
            | x::LeaveWindowMask
            | x::FocusChangeMask
            | x::KeyPressMask
            | x::KeyReleaseMask;
        // SAFETY: one valid XID and a one-element WM_PROTOCOLS list.
        unsafe {
            let mut protocol = self.atom(c"WM_DELETE_WINDOW");
            let pid = std::process::id() as libc::c_ulong;
            (x.XChangeProperty)(
                d,
                win,
                self.atom(c"_NET_WM_PID"),
                x::XA_CARDINAL,
                32,
                x::PropModeReplace,
                (&pid as *const libc::c_ulong).cast(),
                1,
            );
            (x.XSetWMProtocols)(d, win, &mut protocol, 1);
            (x.XSelectInput)(d, win, mask);
            (x.XMoveWindow)(d, win, position.0, position.1);
            (x.XMapWindow)(d, win);
            (x.XFlush)(d);
        }
    }
    pub fn root(&self) -> x::Window {
        // SAFETY: this connection is live.
        unsafe { (self.x.XDefaultRootWindow)(self.d) }
    }
    pub fn property32(&self, id: x::Window, name: x::Atom, ty: x::Atom, values: &[libc::c_ulong]) {
        // SAFETY: Xlib format 32 consumes an array of native unsigned longs.
        unsafe {
            (self.x.XChangeProperty)(
                self.d,
                id,
                name,
                ty,
                32,
                x::PropModeReplace,
                values.as_ptr().cast(),
                values.len() as i32,
            );
        }
    }
    pub fn read32(&self, id: x::Window, name: x::Atom, ty: x::Atom) -> Vec<libc::c_ulong> {
        let (mut actual, mut format, mut count, mut left, mut p) =
            (0, 0, 0, 0, std::ptr::null_mut());
        // SAFETY: inspect type and format before copying Xlib's allocation.
        unsafe {
            let rc = (self.x.XGetWindowProperty)(
                self.d,
                id,
                name,
                0,
                1024,
                0,
                ty,
                &mut actual,
                &mut format,
                &mut count,
                &mut left,
                &mut p,
            );
            if p.is_null() {
                return vec![];
            }
            let values = if rc == 0 && actual == ty && format == 32 && left == 0 {
                // Xlib sign-extends 32-bit properties into long on LP64.
                std::slice::from_raw_parts(p.cast::<libc::c_ulong>(), count as usize)
                    .iter()
                    .map(|value| value & 0xffff_ffff)
                    .collect()
            } else {
                vec![]
            };
            (self.x.XFree)(p.cast());
            values
        }
    }
    pub fn message(&self, dest: x::Window, id: x::Window, name: &CStr, words: [libc::c_long; 5]) {
        let mut msg = x::XClientMessageEvent {
            type_: x::ClientMessage,
            serial: 0,
            send_event: 1,
            display: self.d,
            window: id,
            message_type: self.atom(name),
            format: 32,
            data: Default::default(),
        };
        msg.data.as_longs_mut().copy_from_slice(&words);
        let mask = if dest == self.root() {
            x::SubstructureNotifyMask | x::SubstructureRedirectMask
        } else {
            0
        };
        // SAFETY: XSendEvent copies the complete client message.
        unsafe {
            (self.x.XSendEvent)(
                self.d,
                dest,
                0,
                mask,
                &mut x::XEvent {
                    client_message: msg,
                },
            );
            (self.x.XFlush)(self.d);
        }
    }
    pub fn origin(&self, id: x::Window) -> (i32, i32) {
        let (mut left, mut top, mut child) = (0, 0, 0);
        // SAFETY: translate a live XID and write to three local outputs.
        unsafe {
            (self.x.XTranslateCoordinates)(
                self.d,
                id,
                self.root(),
                0,
                0,
                &mut left,
                &mut top,
                &mut child,
            );
        }
        (left, top)
    }
    pub fn title(&self, id: x::Window, title: &CStr) {
        // SAFETY: Xlib copies the title while its storage is alive.
        unsafe {
            (self.x.XStoreName)(self.d, id, title.as_ptr());
        }
        self.utf8(id, c"_NET_WM_NAME", title.to_bytes());
    }

    pub fn utf8(&self, id: x::Window, property: &CStr, value: &[u8]) {
        // SAFETY: Xlib copies the provided bytes synchronously.
        unsafe {
            (self.x.XChangeProperty)(
                self.d,
                id,
                self.atom(property),
                self.atom(c"UTF8_STRING"),
                8,
                x::PropModeReplace,
                value.as_ptr(),
                value.len() as i32,
            );
        }
    }
    pub fn hints(&self, id: x::Window, owner: Option<x::Window>, modal: bool, maximized: bool) {
        let app = std::env::current_exe()
            .ok()
            .and_then(|p| std::ffi::CString::new(p.file_stem()?.as_encoded_bytes()).ok())
            .unwrap_or_else(|| c"rwg".to_owned());
        // SAFETY: Xlib copies the input strings. Both XIDs belong to this display.
        unsafe {
            let mut class = x::XClassHint {
                res_name: app.as_ptr().cast_mut(),
                res_class: app.as_ptr().cast_mut(),
            };
            (self.x.XSetClassHint)(self.d, id, &mut class);
            if let Some(parent) = owner {
                (self.x.XSetTransientForHint)(self.d, id, parent);
                self.property32(
                    id,
                    self.atom(c"_NET_WM_WINDOW_TYPE"),
                    x::XA_ATOM,
                    &[self.atom(c"_NET_WM_WINDOW_TYPE_DIALOG")],
                );
            }
        }
        let mut state = Vec::new();
        if modal && owner.is_some() {
            state.push(self.atom(c"_NET_WM_STATE_MODAL"));
        }
        if maximized {
            state.extend([
                self.atom(c"_NET_WM_STATE_MAXIMIZED_VERT"),
                self.atom(c"_NET_WM_STATE_MAXIMIZED_HORZ"),
            ]);
        }
        if !state.is_empty() {
            self.property32(id, self.atom(c"_NET_WM_STATE"), x::XA_ATOM, &state);
        }
    }
    pub fn chrome(&self, id: x::Window, win: Window, cmd: PendingChromeCommand) {
        match cmd {
            PendingChromeCommand::Close => win.request_close(),
            PendingChromeCommand::ToggleMaximize => self.message(
                self.root(),
                id,
                c"_NET_WM_STATE",
                [
                    2,
                    self.atom(c"_NET_WM_STATE_MAXIMIZED_VERT") as _,
                    self.atom(c"_NET_WM_STATE_MAXIMIZED_HORZ") as _,
                    1,
                    0,
                ],
            ),
            PendingChromeCommand::Minimize => {
                // SAFETY: this top-level window belongs to the default screen.
                unsafe {
                    (self.x.XIconifyWindow)(self.d, id, (self.x.XDefaultScreen)(self.d));
                }
            }
        }
    }
    pub fn cursor(&self, id: x::Window, icon: CursorIcon) {
        use CursorIcon::*;
        // X11 cursorfont.h glyph numbers. A defined cursor stays referenced
        // by the server until it is replaced or the window is destroyed.
        let glyph = match icon {
            Default => 68,
            Pointer => 60,
            Text => 152,
            Wait => 150,
            Progress => 150,
            Help => 92,
            Crosshair => 34,
            Move => 52,
            NotAllowed => 88,
            EwResize => 108,
            NsResize => 116,
            NeswResize => 12,
            NwseResize => 14,
            Hidden => 0,
        };
        // SAFETY: the two pixmaps are one shared transparent mask. The
        // server copies it into the cursor before we free the pixmap.
        unsafe {
            let cur = if icon == Hidden {
                let p = (self.x.XCreateBitmapFromData)(self.d, id, c"".as_ptr(), 1, 1);
                let mut color = std::mem::zeroed();
                let c = (self.x.XCreatePixmapCursor)(self.d, p, p, &mut color, &mut color, 0, 0);
                (self.x.XFreePixmap)(self.d, p);
                c
            } else {
                (self.x.XCreateFontCursor)(self.d, glyph)
            };
            (self.x.XDefineCursor)(self.d, id, cur);
            if cur != 0 {
                (self.x.XFreeCursor)(self.d, cur);
            }
        }
    }
}

impl Connection {
    pub fn dpi_scale(&self) -> f32 {
        // SAFETY: XGetDefault returns borrowed resource text owned by the display.
        unsafe {
            let p = (self.x.XGetDefault)(self.d, c"Xft".as_ptr(), c"dpi".as_ptr());
            if !p.is_null()
                && let Ok(s) = CStr::from_ptr(p).to_str()
                && let Ok(dpi) = s.parse::<f32>()
                && (48.0..=384.0).contains(&dpi)
            {
                return dpi / 96.;
            }
        }
        1.
    }
    /// Prefer the monitor containing the owner, otherwise the primary.
    pub fn monitor(&self, point: Option<(i32, i32)>) -> (i32, i32, i32, i32) {
        // SAFETY: check the protocol version and copy geometry before releasing the list.
        unsafe {
            if let Ok(randr) = x11_dl::xrandr::Xrandr::open() {
                let (mut major, mut minor, mut count) = (0, 0, 0);
                if (randr.XRRQueryVersion)(self.d, &mut major, &mut minor) != 0
                    && (major, minor) >= (1, 5)
                {
                    let ptr = (randr.XRRGetMonitors)(self.d, self.root(), 1, &mut count);
                    if !ptr.is_null() {
                        let rows = std::slice::from_raw_parts(ptr, count.max(0) as usize);
                        let best = rows
                            .iter()
                            .filter(|m| m.width > 0 && m.height > 0)
                            .max_by_key(|m| {
                                (
                                    point.is_some_and(|(x, y)| {
                                        x >= m.x
                                            && y >= m.y
                                            && x < m.x + m.width
                                            && y < m.y + m.height
                                    }),
                                    m.primary,
                                )
                            })
                            .map(|m| (m.x, m.y, m.width, m.height));
                        (randr.XRRFreeMonitors)(ptr);
                        if let Some(rect) = best {
                            return rect;
                        }
                    }
                }
            }
            let n = (self.x.XDefaultScreen)(self.d);
            (
                0,
                0,
                (self.x.XDisplayWidth)(self.d, n),
                (self.x.XDisplayHeight)(self.d, n),
            )
        }
    }
}
