use rwg_gl::Renderer;
use std::{ffi::CString, ptr, rc::Rc};
use x11_dl::{glx, xlib};

pub(crate) struct Connection {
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
        Ok(Rc::new(Self { x, d }))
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
                renderer: None,
            };
            this.current()?;
            mark("context");
            let mut renderer = Renderer::new(|name| {
                let s = CString::new(name).unwrap();
                (this.g.glXGetProcAddress)(s.as_ptr().cast()).map_or(ptr::null(), |p| p as *const _)
            })?;
            mark("shaders");
            renderer.resize(w, h, scale)?;
            mark("target");
            this.renderer = Some(renderer);
            Ok(this)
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
        self.current()?;
        f(self.renderer.as_mut().unwrap())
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
                std::mem::forget(renderer)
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
