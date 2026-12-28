//! Native Wayland. The compositor owns placement and drives animation ticks.
//! Engine operations are drained after the last borrowed view is released.
mod egl;
mod events;
use rwg_clipboard::{Clipboard, ClipboardError};
use rwg_engine::{
    Document, FramePacing, Modifiers, Window, WindowError, WindowPlacement, WindowSpec, host,
    window::{self, Platform},
};
use rwg_geom::Size;
use rwg_linux_text::Text;
use sctk::{
    compositor::CompositorState,
    output::OutputState,
    reexports::{
        calloop::{EventLoop, LoopHandle, ping::make_ping},
        calloop_wayland_source::WaylandSource,
    },
    registry::RegistryState,
    seat::{
        SeatState,
        pointer::{PointerData, ThemedPointer},
    },
    shell::{
        WaylandSurface,
        xdg::{
            XdgShell,
            window::{Window as XdgWindow, WindowDecorations},
        },
    },
    shm::Shm,
};
use smithay_client_toolkit as sctk;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, QueueHandle,
    globals::registry_queue_init,
    protocol::{wl_keyboard::WlKeyboard, wl_surface::WlSurface},
};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

// The clipboard worker holds a borrowed display. Field drop order joins it first.
struct Selection {
    worker: smithay_clipboard::Clipboard,
    _connection: Connection,
}
impl Clipboard for Selection {
    fn set_text(&mut self, text: &str) -> Result<(), ClipboardError> {
        self.worker.store(text);
        Ok(())
    }
    fn text(&mut self) -> Result<Option<String>, ClipboardError> {
        self.worker
            .load()
            .map(Some)
            .map_err(|e| ClipboardError(err(e)))
    }
}

struct View {
    // Drop EGL before xdg_surface destroys the underlying wl_surface.
    target: Option<egl::Target>,
    window: XdgWindow,
    doc: Document,
    text: Text,
    logical: (i32, i32),
    factor: i32,
    scale: f32,
    maximized: bool,
    visible: bool,
    configured: bool,
    resize: bool,
    waiting: bool,
    pacing: FramePacing,
    next: Instant,
    modal_parent: Option<Window>,
}
impl View {
    fn tick(&mut self, host: &Host) -> Result<Option<Duration>, String> {
        if !self.configured || !self.visible {
            return Ok(None);
        }
        let s = self.window.wl_surface();
        let force = self.resize;
        if force {
            let w = self
                .logical
                .0
                .checked_mul(self.factor)
                .ok_or("Wayland width overflow")?;
            let h = self
                .logical
                .1
                .checked_mul(self.factor)
                .ok_or("Wayland height overflow")?;
            self.scale = crate::scale_override().unwrap_or(self.factor as f32);
            s.set_buffer_scale(self.factor);
            if self.target.is_none() {
                self.target = Some(egl::Target::new(host.display.clone(), s, w, h)?);
            }
            self.target.as_mut().unwrap().resize(w, h, self.scale)?;
            self.doc
                .set_viewport(Size::new(w as f32 / self.scale, h as f32 / self.scale));
            self.resize = false;
        }
        let doc = &mut self.doc;
        let tick = doc.animating()
            && match self.pacing {
                FramePacing::Vsync => !self.waiting,
                FramePacing::Uncapped => true,
                FramePacing::Timer => Instant::now() >= self.next,
            };
        if force || tick || doc.needs_pump() || doc.next_timer_in().is_some_and(|t| t <= 0.) {
            if tick || force {
                doc.begin_animation_frame();
                self.next = Instant::now() + Duration::from_millis(16);
            }
            let stats = doc.pump_timed(&mut self.text);
            if let Some(title) = doc.take_title_change() {
                self.window.set_title(title)
            }
            let request = self.pacing == FramePacing::Vsync && doc.animating() && !self.waiting;
            if request {
                s.frame(&host.qh, s.clone());
                self.waiting = true;
            }
            if force || stats.changed {
                self.target
                    .as_mut()
                    .unwrap()
                    .render(doc, if force { None } else { stats.damage })?;
                doc.frame_rendered(self.pacing);
            } else if request {
                s.commit();
            }
        }
        let mut wait = doc
            .next_timer_in()
            .map(|ms| Duration::from_millis(ms.ceil().clamp(0., i32::MAX as f64) as u64));
        if doc.needs_pump() {
            return Ok(Some(Duration::ZERO));
        }
        if doc.animating() {
            let delay = match self.pacing {
                FramePacing::Vsync if self.waiting => return Ok(wait),
                FramePacing::Timer => self.next.saturating_duration_since(Instant::now()),
                _ => Duration::ZERO,
            };
            wait = Some(wait.unwrap_or(delay).min(delay));
        }
        Ok(wait)
    }
}
struct Host {
    initial: RefCell<Option<(egl::Target, WlSurface)>>,
    views: RefCell<HashMap<Window, RefCell<View>>>,
    compositor: CompositorState,
    shell: XdgShell,
    qh: QueueHandle<State>,
    display: Rc<egl::Display>,
    done: Cell<bool>,
}
impl Host {
    fn with_surface(&self, s: &WlSurface, input: bool, f: impl FnOnce(Window, &mut View)) {
        let _guard = window::platform_enter();
        let views = self.views.borrow();
        for (&id, v) in views.iter() {
            if v.borrow().window.wl_surface() == s {
                if input
                    && views
                        .values()
                        .any(|v| v.borrow().modal_parent == Some(id) && v.borrow().visible)
                {
                    return;
                }
                f(id, &mut v.borrow_mut());
                break;
            }
        }
    }
}
impl Platform for Host {
    fn prepare(&self, doc: &mut Document) {
        doc.set_host_text_input(true)
    }
    fn open(&self, id: Window, mut doc: Document, spec: &WindowSpec) -> Result<(), String> {
        self.prepare(&mut doc);
        doc.use_frame_clock();
        let mut text = Text::default();
        let mut size = spec.size;
        let scale = crate::scale_override().unwrap_or(1.);
        if spec.size_to_content {
            let asked = doc.content_size(&mut text, Size::new(4096., 4096.));
            if let Some(w) = asked.width {
                size.w = w * scale
            }
            if let Some(h) = asked.height {
                size.h = h * scale
            }
        }
        let (target, wl) = match self.initial.take() {
            Some((target, wl)) => (Some(target), wl),
            None => (None, self.compositor.create_surface(&self.qh)),
        };
        let window = self
            .shell
            .create_window(wl, WindowDecorations::RequestServer, &self.qh);
        if let Some(owner) = spec.owner.and_then(|k| {
            self.views
                .borrow()
                .get(&k)
                .map(|v| v.borrow().window.clone())
        }) {
            window.set_parent(Some(&owner))
        }
        if spec.maximized {
            window.set_maximized()
        }
        window.set_title(doc.title().unwrap_or_else(|| "rwg".into()));
        window.set_app_id("rs.rwg.dev");
        window.commit();
        let view = View {
            target,
            window,
            doc,
            text,
            scale,
            logical: (size.w.round().max(1.) as i32, size.h.round().max(1.) as i32),
            factor: 1,
            maximized: false,
            visible: true,
            configured: false,
            resize: true,
            waiting: false,
            pacing: spec.frame_pacing,
            next: Instant::now(),
            modal_parent: spec.owner.filter(|_| spec.modal),
        };
        self.views.borrow_mut().insert(id, RefCell::new(view));
        Ok(())
    }
    fn close(&self, id: Window) {
        self.views.borrow_mut().remove(&id);
        window::window_destroyed(id);
        host::purge_unused_resources()
    }
    fn show(&self, id: Window, show: bool) {
        if let Some(v) = self.views.borrow().get(&id) {
            let mut v = v.borrow_mut();
            if show == v.visible {
                return;
            }
            v.visible = show;
            v.configured = false;
            v.waiting = false;
            if !show {
                v.window.wl_surface().attach(None, 0, 0);
            }
            v.window.commit();
        }
    }
    fn focus(&self, id: Window) {
        self.show(id, true)
    }
    fn placement(&self, id: Window) -> Option<WindowPlacement> {
        let views = self.views.borrow();
        let v = views.get(&id)?.try_borrow().ok()?;
        v.visible.then(|| WindowPlacement {
            position: (0, 0),
            size: v.doc.viewport(),
            maximized: v.maximized,
        })
    }
    fn with_document(
        &self,
        id: Window,
        f: &mut dyn FnMut(&mut Document),
    ) -> Result<(), WindowError> {
        let _guard = window::platform_enter();
        let views = self.views.borrow();
        let mut view = views
            .get(&id)
            .ok_or(WindowError::Closed)?
            .try_borrow_mut()
            .map_err(|_| WindowError::Busy)?;
        f(&mut view.doc);
        Ok(())
    }
    fn quit(&self) {
        self.done.set(true)
    }
}

struct State {
    host: Rc<Host>,
    registry: RegistryState,
    output: OutputState,
    seat: SeatState,
    shm: Shm,
    keyboard: Option<WlKeyboard>,
    pointer: Option<ThemedPointer<PointerData>>,
    focused: Option<WlSurface>,
    mods: Modifiers,
    buttons: u8,
    handle: LoopHandle<'static, Self>,
}
pub(super) struct Session {
    ping: sctk::reexports::calloop::ping::Ping,
    events: EventLoop<'static, State>,
    state: State,
    conn: Connection,
}
impl Session {
    pub fn connect() -> Result<Self, String> {
        let conn = Connection::connect_to_env().map_err(err)?;
        let (globals, queue) = registry_queue_init::<State>(&conn).map_err(err)?;
        let qh = queue.handle();
        let events = EventLoop::try_new().map_err(err)?;
        let handle = events.handle();
        WaylandSource::new(conn.clone(), queue)
            .insert(handle.clone())
            .map_err(err)?;
        if !wayland_egl::is_available() {
            return Err("libwayland-egl unavailable".into());
        }
        let compositor = CompositorState::bind(&globals, &qh).map_err(err)?;
        let display = egl::Display::new(&conn)?;
        // Validate EGL before handing any documents to the platform.
        let wl = compositor.create_surface(&qh);
        let target = egl::Target::new(display.clone(), &wl, 1, 1)?;
        let (ping, source) = make_ping().map_err(err)?;
        handle.insert_source(source, |_, _, _| {}).map_err(err)?;
        let host = Rc::new(Host {
            initial: RefCell::new(Some((target, wl))),
            views: Default::default(),
            done: Cell::new(false),
            compositor,
            shell: XdgShell::bind(&globals, &qh).map_err(err)?,
            display,
            qh: qh.clone(),
        });
        let state = State {
            host,
            registry: RegistryState::new(&globals),
            output: OutputState::new(&globals, &qh),
            seat: SeatState::new(&globals, &qh),
            shm: Shm::bind(&globals, &qh).map_err(err)?,
            keyboard: None,
            pointer: None,
            focused: None,
            mods: Default::default(),
            buttons: 0,
            handle,
        };
        Ok(Self {
            ping,
            events,
            state,
            conn,
        })
    }
    pub fn run(mut self) -> Result<(), String> {
        let ping = self.ping;
        host::set_waker(move || ping.ping());
        // SAFETY: the Selection owns another strong reference to this connection.
        let worker =
            unsafe { smithay_clipboard::Clipboard::new(self.conn.backend().display_ptr().cast()) };
        host::set_clipboard(Selection {
            worker,
            _connection: self.conn.clone(),
        });
        let host = self.state.host.clone();
        window::set_platform(host.clone());
        while !host.done.get() {
            let mut wait = None;
            {
                let _guard = window::platform_enter();
                for v in host.views.borrow().values() {
                    if let Some(d) = v.borrow_mut().tick(&host)? {
                        wait = Some(wait.unwrap_or(d).min(d))
                    }
                }
            }
            if host.done.get() {
                break;
            }
            self.events.dispatch(wait, &mut self.state).map_err(err)?;
        }
        Ok(())
    }
}
