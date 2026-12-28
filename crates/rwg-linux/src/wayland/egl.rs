//! The display outlives every per-window context and the native EGL window.
use super::err;
use khronos_egl as egl;
use rwg_gl::Renderer;
use std::rc::Rc;
use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};
use wayland_egl::WlEglSurface;

pub(super) struct Display {
    api: egl::DynamicInstance<egl::EGL1_5>,
    d: egl::Display,
    config: egl::Config,
    _connection: Connection,
}
impl Display {
    pub fn new(conn: &Connection) -> Result<Rc<Self>, String> {
        // SAFETY: keep the library loaded until all EGL objects are dropped.
        let api = unsafe { egl::DynamicInstance::<egl::EGL1_5>::load_required() }.map_err(err)?;
        const WAYLAND_KHR: u32 = 0x31d8;
        // SAFETY: libwayland's wl_display stays alive in _connection.
        let d = unsafe {
            api.get_platform_display(
                WAYLAND_KHR,
                conn.backend().display_ptr().cast(),
                &[egl::ATTRIB_NONE],
            )
        }
        .map_err(err)?;
        api.initialize(d).map_err(err)?;
        let config = api.bind_api(egl::OPENGL_API).and_then(|_| {
            api.choose_first_config(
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
                let _ = api.terminate(d);
                return Err(format!("EGL OpenGL config: {other:?}"));
            }
        };
        Ok(Rc::new(Self {
            d,
            config,
            api,
            _connection: conn.clone(),
        }))
    }
}
impl Drop for Display {
    fn drop(&mut self) {
        let _ = self.api.terminate(self.d);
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
        let api = &display.api;
        let context = api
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
            unsafe { api.create_window_surface(d, display.config, window.ptr().cast_mut(), None) }
                .inspect_err(|_| {
                    let _ = api.destroy_context(d, context);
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
        let api = &target.display.api;
        // Frame callbacks pace the loop without blocking unrelated windows.
        api.swap_interval(d, 0).map_err(err)?;
        // SAFETY: the dedicated context is current until another window draws.
        // Drop makes this context current again before releasing GL resources.
        let mut renderer = unsafe {
            Renderer::new(|name| {
                api.get_proc_address(name)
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
        self.display
            .api
            .make_current(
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
        self.display
            .api
            .swap_buffers(self.display.d, self.surface)
            .map_err(err)
    }
}
impl Drop for Target {
    fn drop(&mut self) {
        if let Some(r) = self.renderer.take() {
            if self.current().is_ok() {
                drop(r)
            } else {
                r.abandon();
            }
        }
        let d = self.display.d;
        let _ = self.display.api.make_current(d, None, None, None);
        let _ = self.display.api.destroy_surface(d, self.surface);
        let _ = self.display.api.destroy_context(d, self.context);
    }
}
