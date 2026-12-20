//! The display outlives every per-window context and the native EGL window.
use super::err;
use khronos_egl::{self as egl, API};
use rwg_gl::Renderer;
use std::rc::Rc;
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};
use wayland_egl::WlEglSurface;

pub(super) struct Display {
    d: egl::Display,
    config: egl::Config,
    _connection: Connection,
}
impl Display {
    pub fn new(conn: &Connection) -> Result<Rc<Self>, String> {
        const WAYLAND_KHR: u32 = 0x31d8;
        // SAFETY: libwayland's wl_display stays alive in _connection.
        let d = unsafe {
            API.get_platform_display(
                WAYLAND_KHR,
                conn.backend().display_ptr().cast(),
                &[egl::ATTRIB_NONE],
            )
        }
        .map_err(err)?;
        API.initialize(d).map_err(err)?;
        let config = API.bind_api(egl::OPENGL_API).and_then(|_| {
            API.choose_first_config(
                d,
                &[
                    egl::SURFACE_TYPE,
                    egl::WINDOW_BIT,
                    egl::RENDERABLE_TYPE,
                    egl::OPENGL_BIT,
                    egl::RED_SIZE,
                    8,
                    egl::GREEN_SIZE,
                    8,
                    egl::BLUE_SIZE,
                    8,
                    egl::NONE,
                ],
            )
        });
        let config = match config {
            Ok(Some(c)) => c,
            other => {
                let _ = API.terminate(d);
                return Err(format!("EGL OpenGL config: {other:?}"));
            }
        };
        Ok(Rc::new(Self {
            d,
            config,
            _connection: conn.clone(),
        }))
    }
}
impl Drop for Display {
    fn drop(&mut self) {
        let _ = API.terminate(self.d);
    }
}

pub(super) struct Target {
    renderer: Option<Renderer>,
    surface: egl::Surface,
    context: egl::Context,
    window: WlEglSurface,
    display: Rc<Display>,
}
impl Target {
    pub fn new(display: Rc<Display>, wl: &WlSurface, w: i32, h: i32) -> Result<Self, String> {
        let window = WlEglSurface::new(wl.id(), w, h).map_err(err)?;
        let d = display.d;
        let context = API
            .create_context(
                d,
                display.config,
                None,
                &[
                    egl::CONTEXT_MAJOR_VERSION,
                    3,
                    egl::CONTEXT_MINOR_VERSION,
                    3,
                    egl::NONE,
                ],
            )
            .map_err(err)?;
        // SAFETY: the wl_egl_window and its wl_surface outlive the EGL surface.
        let surface =
            unsafe { API.create_window_surface(d, display.config, window.ptr().cast_mut(), None) }
                .inspect_err(|_| {
                    let _ = API.destroy_context(d, context);
                })
                .map_err(err)?;
        let mut target = Self {
            renderer: None,
            surface,
            context,
            window,
            display,
        };
        target.current()?;
        // Frame callbacks pace the loop without blocking unrelated windows.
        API.swap_interval(d, 0).map_err(err)?;
        // SAFETY: the dedicated context is current until another window draws.
        // Drop makes this context current again before releasing GL resources.
        let mut renderer = unsafe {
            Renderer::new(|name| {
                API.get_proc_address(name)
                    .map_or(std::ptr::null(), |p| p as *const _)
            })
        }?;
        renderer.set_fonts(Box::<rwg_linux_text::Text>::default());
        if std::env::var_os("RWG_GL_TRACE").is_some() {
            eprintln!("Wayland EGL {}", renderer.driver());
        }
        target.renderer = Some(renderer);
        Ok(target)
    }
    fn current(&self) -> Result<(), String> {
        API.make_current(
            self.display.d,
            Some(self.surface),
            Some(self.surface),
            Some(self.context),
        )
        .map_err(err)
    }
    pub fn resize(&mut self, w: i32, h: i32, scale: f32) -> Result<(), String> {
        self.current()?;
        self.window.resize(w, h, 0, 0);
        self.renderer.as_mut().unwrap().resize(w, h, scale)
    }
    pub fn render(
        &mut self,
        doc: &rwg_engine::Document,
        damage: Option<rwg_geom::Rect>,
    ) -> Result<(), String> {
        self.current()?;
        let r = self.renderer.as_mut().unwrap();
        r.replay(doc.display_list(), damage, doc.background())?;
        r.present()?;
        API.swap_buffers(self.display.d, self.surface).map_err(err)
    }
}
impl Drop for Target {
    fn drop(&mut self) {
        if let Some(r) = self.renderer.take() {
            if self.current().is_ok() {
                drop(r)
            } else {
                std::mem::forget(r)
            }
        }
        let d = self.display.d;
        let _ = API.make_current(d, None, None, None);
        let _ = API.destroy_surface(d, self.surface);
        let _ = API.destroy_context(d, self.context);
    }
}
