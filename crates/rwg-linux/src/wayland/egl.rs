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
    surface: Option<egl::Surface>,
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
        let mut target = Self {
            renderer: None,
            surface: None,
            context,
            window,
            display,
        };
        target.bind()?;
        let api = &target.display.api;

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
    pub fn probe(display: Rc<Display>, wl: &WlSurface) -> Result<Self, String> {
        let mut target = Self::new(display, wl, 1, 1)?;
        // Mesa swrast can keep the first back buffer until the first swap.
        // Keep the validated context and renderer, but never attach a 1x1
        // buffer to a window. Bind the real drawable at first configure.
        let d = &target.display;
        d.api.make_current(d.d, None, None, None).map_err(err)?;
        d.api
            .destroy_surface(d.d, target.surface.take().unwrap())
            .map_err(err)?;
        Ok(target)
    }
    fn bind(&mut self) -> Result<(), String> {
        let d = &self.display;
        // SAFETY: the native window and its wl_surface outlive this drawable.
        self.surface = Some(
            unsafe {
                d.api
                    .create_window_surface(d.d, d.config, self.window.ptr().cast_mut(), None)
            }
            .map_err(err)?,
        );
        self.current()?;
        // Frame callbacks pace the loop without blocking unrelated windows.
        d.api.swap_interval(d.d, 0).map_err(err)
    }
    fn current(&self) -> Result<(), String> {
        self.display
            .api
            .make_current(
                self.display.d,
                self.surface,
                self.surface,
                Some(self.context),
            )
            .map_err(err)
    }
    pub fn resize(&mut self, w: i32, h: i32, scale: f32) -> Result<(), String> {
        self.window.resize(w, h, 0, 0);
        if self.surface.is_none() {
            self.bind()?
        } else {
            self.current()?
        }
        self.renderer.as_mut().unwrap().resize(w, h, scale)
    }
    #[cfg(feature = "system-drag-drop")]
    pub fn drag_pixels(&mut self, list: &rwg_gfx::DisplayList) -> Result<Vec<u8>, String> {
        let r = self.renderer.as_mut().unwrap();
        r.replay(list, None, rwg_value::Color::TRANSPARENT)?;
        r.pixels()
    }
    pub fn render(
        &mut self,
        doc: &rwg_engine::Document,
        damage: Option<rwg_geom::Rect>,
        chrome: &super::Chrome,
        active: bool,
        maximized: bool,
    ) -> Result<(), String> {
        self.current()?;
        let r = self.renderer.as_mut().unwrap();
        rwg_engine::frame_mark!(
            "damage",
            damage.map_or(0., |v| v.x),
            damage.map_or(0., |v| v.y),
            damage.map_or(doc.viewport().w, |v| v.w),
            damage.map_or(doc.viewport().h, |v| v.h)
        );
        rwg_engine::frame_mark!("draw", doc.display_list().len(), damage.is_none(), 0, 0);
        chrome.paint(r, doc, damage, active, maximized)?;
        rwg_engine::frame_mark!("drawn", 0, 0, 0, 0);
        // Optional serialized control. It relocates work normally deferred
        // until present and is never part of a standard response measurement.
        rwg_engine::frame_mark!(@enabled {
            static SYNC: std::sync::LazyLock<bool> = std::sync::LazyLock::new(||
                std::env::var_os("RWG_PROBE_SYNC").is_some());
            if *SYNC {
                r.finish()?;
                rwg_engine::frame_mark!("finished", 0, 0, 0, 0);
            }
        });
        r.present()?;
        rwg_engine::frame_mark!("present", 0, 0, 0, 0);
        self.display
            .api
            .swap_buffers(self.display.d, self.surface.expect("configured drawable"))
            .map_err(err)?;
        rwg_engine::frame_mark!("swap", 0, 0, 0, 0);
        Ok(())
    }
}
impl Drop for Target {
    fn drop(&mut self) {
        if let Some(r) = self.renderer.take() {
            if self.surface.is_some() && self.current().is_ok() {
                drop(r)
            } else {
                r.abandon();
            }
        }
        let d = self.display.d;
        let _ = self.display.api.make_current(d, None, None, None);
        if let Some(surface) = self.surface.take() {
            let _ = self.display.api.destroy_surface(d, surface);
        }
        let _ = self.display.api.destroy_context(d, self.context);
    }
}

#[test]
#[ignore = "requires a Wayland compositor and EGL"]
fn first_swap_attaches_the_configured_buffer() {
    use rwg_engine::{Window, window};

    let mut session = super::Session::connect().unwrap();
    let host = session.state.host.clone();
    let id = Window::builder()
        .size(360., 240.)
        .html("<div>Static</div>")
        .open();
    assert!(window::start_loop());
    window::set_platform(host.clone());
    for _ in 0..8 {
        session.events.roundtrip(&mut session.state).unwrap();
        if host.views.borrow()[&id].borrow().configured {
            break;
        }
    }
    {
        let _guard = window::platform_enter();
        let views = host.views.borrow();
        let mut view = views[&id].borrow_mut();
        assert!(view.configured);
        view.tick(&host, id).unwrap();
        let size = view.target.as_ref().unwrap().window.get_size();
        assert_eq!(
            size,
            (view.logical.0 * view.factor, view.logical.1 * view.factor)
        );
        assert_ne!(size, (1, 1));
        assert_eq!(
            view.doc.viewport().h + view.chrome.inset(),
            size.1 as f32 / view.scale
        );
        if host.decorations.is_none() {
            assert!(view.chrome.inset() > 0.);
        }
        view.doc.set_title("Updated");
        view.tick(&host, id).unwrap();
        assert_eq!(view.doc.take_title_change(), None);
        view.doc
            .load_html("<title type=system><div role=label>HTML</div></title><div>Body</div>");
        view.tick(&host, id).unwrap();
        assert!(view.chrome.html());
        assert!(view.window.decoration.is_none());
        assert_eq!(view.doc.viewport().h, size.1 as f32 / view.scale);
    }
    id.close();
}
