use rwg_gl::Renderer;
use std::{ffi::CString, ptr, rc::Rc};
use x11_dl::{glx, xlib};

// Foreign windows and atoms can disappear between discovery and the
// next request. Suppress only these protocol races on our own Display.
// Xlib still returns failure for synchronous queries. All other errors
// continue to the application's normal error handler.
unsafe extern "C" fn peer_error(
    _: *mut xlib::Display,
    event: *mut xlib::XErrorEvent,
    _: *mut xlib::xError,
) -> xlib::Bool {
    // SAFETY: Xlib supplies a decoded error for this wire conversion.
    let e = unsafe { &*event };
    // Core X11 request opcodes from Xproto.h.
    let stale = match e.error_code {
        // Change/GetWindowAttributes, Change/Delete/GetProperty, SendEvent, TranslateCoords.
        xlib::BadWindow => matches!(e.request_code, 2 | 3 | 18..=20 | 25 | 40),
        // GetAtomName or a property read/write with a peer-provided atom.
        xlib::BadAtom => matches!(e.request_code, 17..=20),
        // Focus request racing an unmap.
        xlib::BadMatch => e.request_code == 42,
        _ => false,
    };
    (!stale).into()
}

pub(crate) struct Connection {
    pub monitors: std::cell::RefCell<crate::monitors::Monitors>,
    pub present: std::cell::OnceCell<Option<crate::present::Present>>,
    pub x: xlib::Xlib,
    pub d: *mut xlib::Display,
}
impl Connection {
    pub fn open() -> Result<Rc<Self>, String> {
        let x = xlib::Xlib::open().map_err(|e| e.to_string())?;
        // SAFETY: null chooses DISPLAY. The connection is UI-thread local.
        let d = unsafe { (x.XOpenDisplay)(ptr::null()) };
        if d.is_null() {
            return Err("cannot open DISPLAY".into());
        }
        // SAFETY: install display-local converters before exposing the connection.
        unsafe {
            for code in [xlib::BadWindow, xlib::BadAtom, xlib::BadMatch] {
                (x.XESetWireToError)(d, code.into(), Some(peer_error));
            }
        }
        Ok(Rc::new(Self {
            x,
            d,
            monitors: Default::default(),
            present: Default::default(),
        }))
    }
    pub fn atom(&self, name: &std::ffi::CStr) -> xlib::Atom {
        // SAFETY: name is NUL terminated.
        unsafe { (self.x.XInternAtom)(self.d, name.as_ptr(), 0) }
    }
    pub fn fd(&self) -> i32 {
        // SAFETY: valid connection.
        unsafe { (self.x.XConnectionNumber)(self.d) }
    }
}
impl Drop for Connection {
    fn drop(&mut self) {
        // SAFETY: the last user has released all X resources.
        unsafe {
            (self.x.XCloseDisplay)(self.d);
        }
    }
}

pub struct Surface {
    renderer: Option<Renderer>,
    pub(crate) conn: Rc<Connection>,
    g: glx::Glx,
    pub(crate) window: xlib::Window,
    context: glx::GLXContext,
    visual: xlib::XVisualInfo,
    bind_failed: bool,
}
impl Surface {
    pub fn open(title: &str, w: i32, h: i32, scale: f32) -> Result<Self, String> {
        Self::profiled(title, w, h, scale, |_| {})
    }
    /// Observe initialization without adding timing or procfs reads to normal windows.
    pub fn profiled(
        title: &str,
        w: i32,
        h: i32,
        scale: f32,
        mut mark: impl FnMut(&'static str),
    ) -> Result<Self, String> {
        let conn = Connection::open()?;
        mark("x11");
        Self::initialize(conn, title, w, h, scale, mark)
    }
    pub(crate) fn create(
        conn: Rc<Connection>,
        title: &str,
        w: i32,
        h: i32,
        scale: f32,
    ) -> Result<Self, String> {
        Self::initialize(conn, title, w, h, scale, |_| {})
    }
    fn initialize(
        conn: Rc<Connection>,
        title: &str,
        w: i32,
        h: i32,
        scale: f32,
        mut mark: impl FnMut(&'static str),
    ) -> Result<Self, String> {
        let title = CString::new(title).map_err(|e| e.to_string())?;
        if w <= 0 || h <= 0 {
            return Err("invalid window size".into());
        }
        let g = glx::Glx::open().map_err(|e| e.to_string())?;
        // SAFETY: Xlib and GLX run on one thread. Surface drops GL resources
        // before closing the display or unloading either library.
        unsafe {
            let d = conn.d;
            let x = &conn.x;
            let screen = (x.XDefaultScreen)(d);
            let mut attrs = [
                glx::GLX_RGBA,
                glx::GLX_DOUBLEBUFFER,
                glx::GLX_RED_SIZE,
                8,
                glx::GLX_GREEN_SIZE,
                8,
                glx::GLX_BLUE_SIZE,
                8,
                0,
            ];
            let v = (g.glXChooseVisual)(d, screen, attrs.as_mut_ptr());
            if v.is_null() {
                return Err("no GLX visual".into());
            }
            let root = (x.XRootWindow)(d, screen);
            let mut a: xlib::XSetWindowAttributes = std::mem::zeroed();
            a.colormap = (x.XCreateColormap)(d, root, (*v).visual, xlib::AllocNone);
            let window = (x.XCreateWindow)(
                d,
                root,
                0,
                0,
                w as _,
                h as _,
                0,
                (*v).depth,
                xlib::InputOutput as _,
                (*v).visual,
                xlib::CWColormap,
                &mut a,
            );
            (x.XStoreName)(d, window, title.as_ptr());
            (x.XFreeColormap)(d, a.colormap);
            mark("visual");
            let visual = *v;
            let context = (g.glXCreateContext)(d, v, ptr::null_mut(), 1);
            (x.XFree)(v.cast());
            if context.is_null() {
                (x.XDestroyWindow)(d, window);
                return Err("no GLX context".into());
            }
            let mut this = Self {
                conn,
                g,
                window,
                context,
                visual,
                bind_failed: false,
                renderer: None,
            };
            this.current()?;
            mark("context");
            let mut renderer = this.new_renderer()?;
            mark("shaders");
            renderer.resize(w, h, scale)?;
            mark("target");
            this.renderer = Some(renderer);
            Ok(this)
        }
    }
    fn new_renderer(&self) -> Result<Renderer, String> {
        // SAFETY: this dedicated context is current and outlives the renderer.
        unsafe {
            Renderer::new(|name| {
                let s = CString::new(name).unwrap();
                (self.g.glXGetProcAddress)(s.as_ptr().cast()).map_or(ptr::null(), |p| p as *const _)
            })
        }
    }

    fn rebuild(&mut self) -> Result<(), String> {
        // SAFETY: the visual points into the same live Display. Keep the
        // old context until its replacement has successfully bound.
        unsafe {
            let d = self.conn.d;
            let next = (self.g.glXCreateContext)(d, &mut self.visual, ptr::null_mut(), 1);
            if next.is_null() {
                return Err("cannot recreate GLX context".into());
            }
            if (self.g.glXMakeCurrent)(d, self.window, next) == 0 {
                (self.g.glXDestroyContext)(d, next);
                return Err("cannot bind replacement GLX context".into());
            }
            let old = self.renderer.take().unwrap();
            let (w, h, scale) = old.target_size();
            let fonts = old.abandon();
            (self.g.glXDestroyContext)(d, self.context);
            self.context = next;
            self.bind_failed = false;
            let mut renderer = self.new_renderer()?;
            renderer.resize(w, h, scale)?;
            if let Some(fonts) = fonts {
                renderer.set_fonts(fonts);
            }
            self.renderer = Some(renderer);
        }
        Ok(())
    }

    // Only replay host-owned rendering. A public draw callback may have
    // side effects and must never be invoked twice. Bound retries to one.
    pub(crate) fn retained(
        &mut self,
        paint: impl Fn(&mut Self, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        match paint(self, false) {
            Err(_)
                if self.bind_failed
                    || self.renderer.as_ref().is_some_and(Renderer::context_lost) =>
            {
                self.rebuild()?;
                paint(self, true)
            }
            other => other,
        }
    }

    pub(crate) fn view(
        &mut self,
        doc: &rwg_engine::Document,
        root: rwg_dom::NodeId,
        expose: bool,
    ) -> Result<(), String> {
        self.retained(|surface, reset| {
            if !expose || reset {
                let Some(list) = doc.view_display_list(root) else {
                    return Ok(());
                };
                surface.draw(|r| r.replay(list, None, doc.background()))?;
            }
            surface.swap()
        })
    }

    pub(crate) fn pixels(&self) -> Result<(i32, i32), String> {
        // SAFETY: query this surface's live window before a desktop DPI update.
        unsafe {
            let mut a = std::mem::zeroed();
            if (self.conn.x.XGetWindowAttributes)(self.conn.d, self.window, &mut a) == 0 {
                return Err("cannot read window geometry".into());
            }
            Ok((a.width, a.height))
        }
    }
    fn current(&self) -> Result<(), String> {
        // SAFETY: both handles belong to this display.
        if unsafe { (self.g.glXMakeCurrent)(self.conn.d, self.window, self.context) } == 0 {
            return Err("glXMakeCurrent".into());
        }
        Ok(())
    }
    pub fn draw<R>(
        &mut self,
        f: impl FnOnce(&mut Renderer) -> Result<R, String>,
    ) -> Result<R, String> {
        self.current().inspect_err(|_| self.bind_failed = true)?;
        f(self.renderer.as_mut().ok_or("GLX renderer unavailable")?)
    }
    pub fn swap(&mut self) -> Result<(), String> {
        self.draw(|r| r.present())?;
        // SAFETY: current double-buffered drawable.
        unsafe { (self.g.glXSwapBuffers)(self.conn.d, self.window) }
        Ok(())
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        if let Some(renderer) = self.renderer.take() {
            if self.current().is_ok() {
                drop(renderer)
            } else {
                renderer.abandon();
            }
        }
        // SAFETY: release current context, then the native resources.
        unsafe {
            let d = self.conn.d;
            (self.g.glXMakeCurrent)(d, 0, ptr::null_mut());
            (self.g.glXDestroyContext)(d, self.context);
            (self.conn.x.XDestroyWindow)(d, self.window);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires GLX"]
    fn rebuild_preserves_drawable_scale_and_retained_content() {
        let mut s = Surface::open("recover", 120, 90, 1.5).unwrap();
        let original = (s.window, s.context);
        let mut doc = rwg_engine::Document::new();
        doc.set_viewport(rwg_geom::Size::new(80., 60.));
        doc.load_html("<div style='background:red'>Test</div>");
        doc.pump(&mut crate::Text::default());
        let paint = |surface: &mut Surface| {
            surface.draw(|r| {
                assert_eq!(r.target_size(), (120, 90, 1.5));
                r.replay(doc.display_list(), None, doc.background())?;
                r.pixels()
            })
        };
        s.draw(|r| {
            r.set_fonts(Box::<crate::Text>::default());
            Ok(())
        })
        .unwrap();
        let before = paint(&mut s).unwrap();
        assert!(
            before
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p[0] > 200 && p[1] < 40)
        );
        s.retained(|surface, reset| {
            if !reset {
                surface.bind_failed = true;
                return Err("simulated bind failure".into());
            }
            assert_eq!(surface.window, original.0);
            assert_ne!(surface.context, original.1);
            assert!(paint(surface)? == before);
            Ok(())
        })
        .unwrap();
        let current = s.context;
        assert!(
            s.retained(|_, _| Err("ordinary drawing failure".into()))
                .is_err()
        );
        assert_eq!(s.context, current);
    }

    #[test]
    #[ignore = "requires X11"]
    fn disappearing_peer_does_not_close_display() {
        let c = Connection::open().unwrap();
        // SAFETY: use an already destroyed test window to exercise both
        // asynchronous writes and synchronous property queries.
        unsafe {
            let w = (c.x.XCreateSimpleWindow)(c.d, c.root(), 0, 0, 1, 1, 0, 0, 0);
            (c.x.XDestroyWindow)(c.d, w);
            c.message(w, w, c"XdndLeave", [0; 5]);
            assert!(c.read32(w, xlib::XA_WM_NAME, xlib::XA_STRING).is_empty());
            assert!((c.x.XGetAtomName)(c.d, 0x7fff_ffff).is_null());
            (c.x.XSync)(c.d, 0);
            assert_ne!(c.atom(c"RWG_ALIVE"), 0);
        }
    }
}
