//! Native Wayland. The compositor owns placement and drives animation ticks.
//! Engine operations are drained after the last borrowed view is released.
mod clipboard;
mod egl;
mod events;
mod xkb;
use crate::chrome::Chrome;
use crate::event_loop::{EventLoop, Step};
use rwg_clipboard::{Clipboard, ClipboardError};
use rwg_engine::{
    Document, FramePacing, Modifiers, Window, WindowError, WindowPlacement, WindowSpec, host,
    window::{self, Platform},
};
use rwg_geom::{Rect, Size};
use rwg_linux_text::Text;
use std::os::fd::{AsFd, AsRawFd};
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
use wayland_client::{
    Dispatch, EventQueue, Proxy, backend::WaylandError, globals::GlobalListContents, protocol::*,
};
use wayland_protocols::xdg::{
    decoration::zv1::client::{
        zxdg_decoration_manager_v1 as decorations, zxdg_toplevel_decoration_v1 as decoration,
    },
    shell::client::{xdg_surface, xdg_toplevel, xdg_wm_base},
};

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

struct ShellWindow {
    surface: WlSurface,
    role: xdg_surface::XdgSurface,
    top: xdg_toplevel::XdgToplevel,
    decoration: Option<decoration::ZxdgToplevelDecorationV1>,
}
impl Drop for ShellWindow {
    fn drop(&mut self) {
        if let Some(d) = &self.decoration {
            d.destroy()
        }
        self.top.destroy();
        self.role.destroy();
        self.surface.destroy();
    }
}
struct Configure {
    width: i32,
    height: i32,
    maximized: bool,
    active: bool,
}
// Every input event reaches the document. Only the GL submission waits
// for the compositor. Keep all damage since the last rendered buffer,
// including full damage (which is distinct from an idle pump).
#[derive(Default, Debug, PartialEq)]
enum Damage {
    #[default]
    Idle,
    Region(Rect),
    Full,
}
impl Damage {
    fn include(&mut self, next: Option<Rect>) {
        *self = match (&*self, next) {
            (Self::Full, _) | (_, None) => Self::Full,
            (Self::Idle, Some(r)) => Self::Region(r),
            (Self::Region(a), Some(b)) => Self::Region(a.union(b)),
        };
    }

    // A non-gesture update can present the accumulated damage immediately.
    // After the last input, the callback alone must release the final frame.
    fn take_for_render(&mut self, waiting: bool, immediate: bool) -> Self {
        if waiting && !immediate {
            Self::Idle
        } else {
            std::mem::take(self)
        }
    }
}

#[test]
fn gesture_damage_survives_idle_pumps_until_the_callback() {
    let a = Rect::new(1., 10., 50., 40.);
    let b = Rect::new(5., 30., 80., 18.);
    let mut damage = Damage::Idle;
    damage.include(Some(a));
    assert_eq!(damage.take_for_render(false, false), Damage::Region(a));
    damage.include(Some(a));
    assert_eq!(damage.take_for_render(true, false), Damage::Idle);
    damage.include(Some(b));
    assert_eq!(damage.take_for_render(true, false), Damage::Idle);
    assert_eq!(
        damage.take_for_render(false, false),
        Damage::Region(a.union(b))
    );
    assert_eq!(damage, Damage::Idle);
    damage.include(Some(b));
    damage.include(None);
    damage.include(Some(a));
    assert_eq!(damage.take_for_render(true, true), Damage::Full);
    assert_eq!(damage.take_for_render(false, false), Damage::Idle);
}

struct View {
    // Drop EGL before xdg_surface destroys the underlying wl_surface.
    target: Option<egl::Target>,
    window: ShellWindow,
    outputs: Vec<wl_output::WlOutput>,
    pending: Option<Configure>,
    pending_server: Option<bool>,
    chrome: Chrome,
    active: bool,
    normal: (i32, i32),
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
    gesture: bool,
    damage: Damage,
    pacing: FramePacing,
    next: Instant,
    modal_parent: Option<Window>,
}
impl ShellWindow {
    fn command(&self, id: Window, maximized: bool, cmd: rwg_engine::PendingChromeCommand) {
        use rwg_engine::PendingChromeCommand::*;
        match cmd {
            Minimize => self.top.set_minimized(),
            ToggleMaximize if maximized => self.top.unset_maximized(),
            ToggleMaximize => self.top.set_maximized(),
            Close => id.request_close(),
        }
    }
}

impl View {
    fn tick(&mut self, host: &Host, id: Window) -> Result<Option<Duration>, String> {
        if !self.configured || !self.visible {
            return Ok(None);
        }
        let s = &self.window.surface;
        let mut force = self.resize;
        if let Some(cmd) = self.doc.take_pending_chrome_command() {
            self.window.command(id, self.maximized, cmd);
        }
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
            self.doc.set_viewport(Size::new(
                w as f32 / self.scale,
                h as f32 / self.scale - self.chrome.inset(),
            ));
            self.resize = false;
        }
        let doc = &mut self.doc;
        let gesture = std::mem::take(&mut self.gesture);
        let ready = !self.waiting && self.damage != Damage::Idle;
        let tick = doc.animating()
            && match self.pacing {
                FramePacing::Vsync => !self.waiting,
                FramePacing::Uncapped => true,
                FramePacing::Timer => Instant::now() >= self.next,
            };
        if self.chrome.dirty
            || ready
            || force
            || tick
            || doc.needs_pump()
            || doc.next_timer_in().is_some_and(|t| t <= 0.)
        {
            if tick || force {
                doc.begin_animation_frame();
                self.next = Instant::now() + Duration::from_millis(16);
            }
            rwg_engine::frame_mark!("pump", 0, 0, 0, 0);
            let stats = doc.pump_timed(&mut self.text);
            rwg_engine::frame_mark!(
                "pumped",
                stats.restyle.as_nanos(),
                stats.layout.as_nanos(),
                stats.paint.as_nanos(),
                stats.changed
            );
            let old = self.chrome.inset();
            if self.chrome.sync(doc) {
                // A decoration object cannot be created after attaching a
                // buffer. Keep using CSD once the page owns the title bar.
                if let Some(d) = self.window.decoration.take() {
                    d.destroy();
                }
                self.pending_server = None;
                self.chrome.server_decorated(false, doc);
                let mut size = doc.viewport();
                size.h += old - self.chrome.inset();
                doc.set_viewport(size);
                doc.pump(&mut self.text);
                force = true;
            }
            if let Some(title) = doc.take_title_change() {
                self.chrome.title_changed(&title);
                self.window.top.set_title(title)
            }
            let caption = std::mem::take(&mut self.chrome.dirty);
            if force {
                self.damage = Damage::Full;
            } else {
                if stats.changed {
                    self.damage.include(stats.damage.map(|mut r| {
                        r.y += self.chrome.inset();
                        r
                    }));
                }
                if caption {
                    self.damage.include(Some(self.chrome.strip(doc)));
                }
            }

            // Keep pumping while a gesture is in flight. A caption change,
            // resize or independent update can flush the shared buffer.
            let paced = self.pacing == FramePacing::Vsync;
            let scroll = gesture && stats.changed;
            let immediate = force || caption || (stats.changed && !gesture);
            let present = self
                .damage
                .take_for_render(paced && self.waiting, immediate);
            let request = paced && !self.waiting && (doc.animating() || scroll || ready);
            if request {
                s.frame(&host.qh, s.clone());
                self.waiting = true;
            }
            if present != Damage::Idle {
                let damage = if let Damage::Region(r) = present {
                    Some(r)
                } else {
                    None
                };
                self.target.as_mut().unwrap().render(
                    doc,
                    damage,
                    &self.chrome,
                    self.active,
                    self.maximized,
                )?;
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
    events: EventLoop,
    compositor: wl_compositor::WlCompositor,
    decorations: Option<decorations::ZxdgDecorationManagerV1>,
    shell: xdg_wm_base::XdgWmBase,
    qh: QueueHandle<State>,
    display: Rc<egl::Display>,
    done: Cell<bool>,
}
impl Host {
    fn with_surface(&self, s: &WlSurface, input: bool, f: impl FnOnce(Window, &mut View)) {
        let _guard = window::platform_enter();
        let views = self.views.borrow();
        for (&id, v) in views.iter() {
            if &v.borrow().window.surface == s {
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
        doc.set_host_text_input(true);
    }
    fn open(&self, id: Window, mut doc: Document, spec: &WindowSpec) -> Result<(), String> {
        self.prepare(&mut doc);
        doc.use_frame_clock();
        let mut text = Text::default();
        let dark = doc.dark_scheme();
        let chrome = Chrome::new(&mut doc, dark);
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
            None => (None, self.compositor.create_surface(&self.qh, ())),
        };
        let role = self.shell.get_xdg_surface(&wl, &self.qh, wl.clone());
        let top = role.get_toplevel(&self.qh, wl.clone());
        let decoration = self
            .decorations
            .as_ref()
            .filter(|_| !chrome.html())
            .map(|manager| {
                let d = manager.get_toplevel_decoration(&top, &self.qh, wl.clone());
                d.set_mode(decoration::Mode::ServerSide);
                d
            });
        if let Some(owner) = spec.owner.and_then(|k| {
            self.views
                .borrow()
                .get(&k)
                .map(|v| v.borrow().window.top.clone())
        }) {
            top.set_parent(Some(&owner))
        }
        if spec.maximized {
            top.set_maximized()
        }
        top.set_title(
            doc.take_title_change()
                .or_else(|| doc.title())
                .unwrap_or_else(|| "rwg".into()),
        );
        top.set_app_id("rs.rwg.dev".into());
        wl.commit();
        let window = ShellWindow {
            surface: wl,
            role,
            top,
            decoration,
        };
        let logical = (size.w.round().max(1.) as i32, size.h.round().max(1.) as i32);
        let view = View {
            pending_server: Some(false),
            chrome,
            active: false,
            normal: logical,
            target,
            window,
            outputs: vec![],
            pending: None,
            doc,
            text,
            scale,
            logical,
            factor: 1,
            maximized: false,
            visible: true,
            configured: false,
            resize: true,
            waiting: false,
            gesture: false,
            damage: Damage::Idle,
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
            v.gesture = false;
            v.damage = Damage::Idle;
            if !show {
                v.window.surface.attach(None, 0, 0);
            }
            v.window.surface.commit();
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
    outputs: HashMap<u32, (wl_output::WlOutput, i32)>,
    seat: Option<(u32, wl_seat::WlSeat)>,
    keyboard: Option<WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    cursor: WlSurface,
    #[cfg(feature = "system-drag-drop")]
    shm: wl_shm::WlShm,
    theme: wayland_cursor::CursorTheme,
    input: events::Input,
    xkb: xkb::Keyboard,
    clipboard: clipboard::Selection,
    #[cfg(feature = "system-drag-drop")]
    drags: clipboard::Drags,
}
pub(super) struct Session {
    events: EventQueue<State>,
    state: State,
    conn: Connection,
}
impl Session {
    pub fn connect() -> Result<Self, String> {
        let conn = Connection::connect_to_env().map_err(err)?;
        let (globals, events) = registry_queue_init::<State>(&conn).map_err(err)?;
        let qh = events.handle();
        let xkb = xkb::Keyboard::new()?;
        if !wayland_egl::is_available() {
            return Err("libwayland-egl unavailable".into());
        }
        let compositor: wl_compositor::WlCompositor = globals.bind(&qh, 3..=5, ()).map_err(err)?;
        let display = egl::Display::new(&conn)?;
        let wl = compositor.create_surface(&qh, ());
        let target = egl::Target::probe(display.clone(), &wl)?;
        let cursor = compositor.create_surface(&qh, ());
        let shm: wl_shm::WlShm = globals.bind(&qh, 1..=1, ()).map_err(err)?;
        let theme = wayland_cursor::CursorTheme::load(&conn, shm.clone(), 24).map_err(err)?;
        let host = Rc::new(Host {
            initial: RefCell::new(Some((target, wl))),
            views: Default::default(),
            events: EventLoop::new()?,
            compositor,
            shell: globals.bind(&qh, 1..=5, ()).map_err(err)?,
            decorations: globals.bind(&qh, 1..=1, ()).ok(),
            display,
            qh: qh.clone(),
            done: Cell::new(false),
        });
        let clipboard =
            clipboard::Selection::new(conn.clone(), qh, globals.bind(&host.qh, 1..=3, ()).ok());
        let mut state = State {
            host,
            outputs: Default::default(),
            seat: None,
            keyboard: None,
            pointer: None,
            cursor,
            #[cfg(feature = "system-drag-drop")]
            shm,
            theme,
            input: Default::default(),
            xkb,
            clipboard,
            #[cfg(feature = "system-drag-drop")]
            drags: Default::default(),
        };
        for g in globals.contents().clone_list() {
            state.global(globals.registry(), g.name, &g.interface, g.version);
        }
        Ok(Self {
            events,
            state,
            conn,
        })
    }
    pub fn run(mut self) -> Result<(), String> {
        let host = self.state.host.clone();
        host.events.install();
        #[cfg(feature = "data-object")]
        self.state.clipboard.install();
        host::set_clipboard(self.state.clipboard.clone());
        window::set_platform(host.clone());
        host.events.run(
            self.conn.as_fd().as_raw_fd(),
            crate::event_loop::poll,
            |poll| {
                if host.done.get() {
                    return Ok(Step::Exit);
                }
                self.events.dispatch_pending(&mut self.state).map_err(err)?;
                // A leave followed by enter in the same dispatch can be
                // a switch between our windows without a fresh selection.
                if std::mem::take(&mut self.state.input.lost_focus) {
                    self.state.clipboard.lost_focus();
                }
                let mut wait = self.state.repeat();
                {
                    let _guard = window::platform_enter();
                    for (&id, v) in host.views.borrow().iter() {
                        if let Some(d) = v.borrow_mut().tick(&host, id)? {
                            wait = Some(wait.unwrap_or(d).min(d))
                        }
                    }
                }
                if host.done.get() {
                    return Ok(Step::Exit);
                }
                #[cfg(feature = "system-drag-drop")]
                self.state.drags.prepare(poll);
                self.state.clipboard.prepare(poll);
                // Pair every prepare_read with a read or a dropped guard, even on a
                // timer, a remote wake, or socket backpressure.
                let Some(guard) = self.events.prepare_read() else {
                    return Ok(Step::Retry);
                };
                match self.conn.flush() {
                    Ok(()) => {}
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        poll.flags |= libc::POLLOUT
                    }
                    Err(e) => return Err(err(e)),
                }
                if let Some(d) = wait {
                    poll.deadline((d.as_secs_f64() * 1000.).ceil() as i32)
                }
                Ok(Step::Wait(guard))
            },
            |guard, ready| {
                if ready.display & libc::POLLIN != 0 {
                    match guard.read() {
                        Ok(_) => {}
                        Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                        Err(e) => return Err(err(e)),
                    }
                } else {
                    drop(guard)
                }
                Ok(())
            },
        )
    }
}
