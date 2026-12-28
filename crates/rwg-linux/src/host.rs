use crate::{Surface, clipboard::Selection, dialog_view::Dialog, input, surface::Connection};
#[cfg(feature = "system-dialogs")]
use rwg_engine::system_dialogs::*;
use rwg_engine::{
    Document, FramePacing, ViewRequest, Window, WindowError, WindowPlacement, WindowSpec, host,
    window::{self, Platform},
};
use rwg_geom::{Rect, Size};
use rwg_linux_text::Text;
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::CString,
    os::{fd::AsRawFd, unix::net::UnixDatagram},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};
use x11_dl::xlib as x;

struct FrameClock {
    display: Option<crate::present::Subscription>,
    next: Instant,
    pacing: FramePacing,
}

impl FrameClock {
    fn new(doc: &mut Document, requested: FramePacing) -> Self {
        doc.use_frame_clock();
        Self {
            next: Instant::now(),
            display: None,
            pacing: match requested {
                FramePacing::Uncapped => FramePacing::Uncapped,
                FramePacing::Timer | FramePacing::Vsync => FramePacing::Timer,
            },
        }
    }

    fn for_surface(doc: &mut Document, requested: FramePacing, surface: &Surface) -> Self {
        let mut clock = Self::new(doc, requested);
        if requested == FramePacing::Vsync
            && let Some(sub) = crate::present::Subscription::new(&surface.conn, surface.window)
        {
            clock.display = Some(sub);
            clock.pacing = FramePacing::Vsync;
        }
        clock
    }
    fn tick(&mut self, doc: &mut Document, now: Instant) -> bool {
        if now < self.next || !doc.animating() {
            return false;
        }
        if let Some(sub) = &mut self.display {
            if sub.pending {
                // A server advertising Present may stop sending callbacks.
                self.display = None;
                self.pacing = FramePacing::Timer;
            } else {
                sub.request();
                self.next = now + Duration::from_millis(150);
            }
        }
        // Start-to-start pacing includes layout, replay and swap. A late
        // frame samples the current time once, without replaying missed ticks.
        if self.pacing == FramePacing::Timer {
            self.next = now + Duration::from_millis(16);
        }
        doc.begin_animation_frame();
        true
    }
}

/// Automatic blinking uses the poll timeout independently of the animation
/// clock. A change of field or editing activity grants a full visible phase.
#[derive(Default)]
struct CaretTimer(Option<(rwg_engine::CaretBlink, Instant)>);

impl CaretTimer {
    fn sync(&mut self, doc: &Document, visible: bool, now: Instant) {
        let wanted = visible.then(|| doc.caret_blink()).flatten();
        if self.0.map(|(blink, _)| blink) != wanted {
            self.0 =
                wanted.map(|blink| (blink, now + blink.interval.max(Duration::from_millis(1))));
        }
    }

    fn tick(&mut self, doc: &mut Document, now: Instant) -> bool {
        let Some((blink, deadline)) = self.0 else {
            return false;
        };
        if now < deadline {
            return false;
        }
        // Input can arrive at the deadline, before this frame's pump.
        self.0 = None;
        doc.caret_blink() == Some(blink) && doc.blink_caret()
    }

    fn timeout(&self, now: Instant) -> i32 {
        self.0.map_or(i32::MAX, |(_, at)| {
            (at.saturating_duration_since(now).as_secs_f64() * 1000.).ceil() as i32
        })
    }
}

struct View {
    popup: Option<crate::popup::Popup>,
    menus: crate::menus::Menus,
    pointer: input::Pointer,
    placement: window::SelectPopupPlacement,
    owner: Option<Window>,
    modal: bool,
    maximized: bool,
    restored: Size,
    cursor: rwg_engine::CursorIcon,
    #[cfg(feature = "a11y")]
    access: crate::a11y::Accessibility,
    ime: crate::ime::Input,
    focused: Option<x::Window>,
    focus_changed: bool,
    dialogs: Vec<Dialog>,
    clock: FrameClock,
    surface: Surface,
    doc: Document,
    text: Text,
    scale: f32,
    pressed: [bool; 256],
    position: (i32, i32),
    visible: bool,
    exposed: bool,
    dirty: bool,
    chrome: crate::chrome::Chrome,
    caret: CaretTimer,
}

impl View {
    fn new(
        conn: Rc<Connection>,
        mut doc: Document,
        spec: &WindowSpec,
        owner: Option<x::Window>,
        initial: Option<Surface>,
        prefs: crate::desktop::Preferences,
    ) -> Result<Self, String> {
        doc.set_host_text_input(true);
        doc.set_split_popup_views(true);
        doc.set_dialog_views(true);
        let mut text = Text::default();
        let anchor = spec
            .position
            .or_else(|| owner.map(|id| conn.origin(id)))
            .map(|(x, y)| Rect::new(x as _, y as _, spec.size.w, spec.size.h));
        let monitor = conn.output(anchor);
        let scale = monitor.scale;
        let desktop_dark = {
            prefs.apply(Default::default(), &mut doc, None);
            prefs.dark()
        };
        let chrome = crate::chrome::Chrome::new(&mut doc, desktop_dark);
        let d = conn.d;
        let work = crate::menus::work_area(&conn, monitor.bounds);
        let (sx, sy, sw, sh) = (work.x as i32, work.y as i32, work.w as i32, work.h as i32);
        let mut size = spec.size;
        if spec.size_to_content {
            let asked =
                doc.content_size(&mut text, Size::new(sw as f32 / scale, sh as f32 / scale));
            if let Some(w) = asked.width {
                size.w = w * scale
            }
            if let Some(h) = asked.height {
                size.h = h * scale
            }
        }
        let (w, h) = (size.w.round().max(1.) as i32, size.h.round().max(1.) as i32);
        let position = spec
            .position
            .unwrap_or((sx + (sw - w) / 2, sy + (sh - h) / 2));
        let title = doc.title().unwrap_or_else(|| "rwg".into());
        let mut surface = if let Some(mut surface) = initial {
            // SAFETY: this connection owns the unmapped window.
            unsafe {
                (conn.x.XResizeWindow)(conn.d, surface.window, w as _, h as _);
            }
            surface.draw(|r| r.resize(w, h, scale))?;
            surface
        } else {
            Surface::create(conn.clone(), &title, w, h, scale)?
        };
        surface.draw(|r| {
            r.set_fonts(Box::<Text>::default());
            doc.set_viewport(r.size());
            Ok(())
        })?;
        let win = surface.window;
        #[cfg(feature = "system-drag-drop")]
        conn.property32(win, conn.atom(c"XdndAware"), x::XA_ATOM, &[5]);
        conn.hints(win, owner, spec.modal, spec.maximized);
        if let Ok(t) = CString::new(title) {
            conn.title(win, &t);
        }
        chrome.decorations(&surface);
        conn.map_toplevel(win, position);
        Ok(Self {
            chrome,
            clock: FrameClock::for_surface(&mut doc, spec.frame_pacing, &surface),
            caret: CaretTimer::default(),
            popup: None,
            menus: Default::default(),
            pointer: Default::default(),
            placement: spec.select_popup_placement,
            owner: spec.owner,
            modal: spec.modal,
            maximized: spec.maximized,
            restored: doc.viewport(),
            cursor: Default::default(),
            #[cfg(feature = "a11y")]
            access: crate::a11y::Accessibility::new(&doc),
            ime: crate::ime::Input::new(d, win),
            focused: None,
            focus_changed: false,
            dialogs: Vec::new(),
            surface,
            doc,
            text,
            scale,
            pressed: [false; 256],
            position,
            visible: true,
            exposed: true,
            dirty: true,
        })
    }
    fn dialog_for(&self, id: x::Window) -> Option<usize> {
        self.dialogs.iter().position(|v| v.surface.window == id)
    }

    fn modal(&self) -> Option<&Dialog> {
        self.dialogs.iter().rev().find(|v| v.modal)
    }

    fn sync_ime(&mut self) {
        self.ime.sync(
            &mut self.doc,
            self.focused == Some(self.surface.window),
            self.scale,
            &self.menus,
        );
        for v in &mut self.dialogs {
            v.ime.sync(
                &mut self.doc,
                self.focused == Some(v.surface.window),
                self.scale,
                &self.menus,
            );
        }
    }

    fn sync_views(&mut self) -> Result<bool, String> {
        let requests = self.doc.take_view_requests();
        if requests.is_empty() {
            return Ok(false);
        }
        for request in requests {
            if matches!(request, ViewRequest::Close { root } | ViewRequest::PopupClose { root, .. } if self.pointer.scroll_view == Some(root))
            {
                self.pointer.end_scroll(&mut self.doc);
            }
            match request {
                ViewRequest::Tip { root } => {
                    let view = self.doc.pointer_view();
                    let owner = self.menus.parent(&self.surface, view).or_else(|| {
                        self.dialogs
                            .iter()
                            .find(|d| Some(d.root) == view)
                            .map(|d| &d.surface)
                    });
                    if let Some(owner) = owner {
                        self.pointer.tips.open(
                            owner,
                            &mut self.doc,
                            &mut self.text,
                            root,
                            self.scale,
                        );
                    } else {
                        self.pointer.tips.leave(&mut self.doc);
                    }
                }
                ViewRequest::Open { root, title, modal } => {
                    self.pointer.tips.leave(&mut self.doc);
                    let owner = self
                        .dialogs
                        .iter()
                        .rev()
                        .find(|d| d.modal)
                        .map_or(&self.surface, |d| &d.surface);
                    if let Some(dialog) = Dialog::open(
                        owner,
                        &mut self.doc,
                        &mut self.text,
                        &self.chrome,
                        self.scale,
                        (root, title, modal),
                    )? {
                        self.dialogs.push(dialog);
                    }
                }
                ViewRequest::Close { root } => {
                    self.pointer.tips.close(root, &self.doc);
                    if let Some(i) = self.dialogs.iter().position(|d| d.root == root) {
                        self.pointer.tips.leave(&mut self.doc);
                        let dialog = self.dialogs.remove(i);
                        if self.doc.pointer_view() == Some(root) {
                            self.doc.set_pointer_view(None);
                        }
                        if self.focused == Some(dialog.surface.window) {
                            self.focused = None;
                            self.pressed.fill(false);
                            let owner = self.modal().map_or(&self.surface, |d| &d.surface);
                            owner.conn.activate(owner.window);
                        }
                    }
                }
                _ => {
                    let owner = self
                        .dialogs
                        .iter()
                        .rev()
                        .find(|d| Some(d.surface.window) == self.focused)
                        .map_or(&self.surface, |d| &d.surface);
                    self.menus
                        .request(request, owner, &mut self.doc, &mut self.text, self.scale);
                }
            }
        }
        // Measurement may pump and enqueue more requests. Replay current lists
        // now and poll again without sleeping.
        Ok(true)
    }

    fn configure(&mut self, w: i32, h: i32) -> Result<(), String> {
        let c = &self.surface.conn;
        let origin = c.origin(self.surface.window);
        let extents = c.frame_extents(self.surface.window);
        if !self.maximized {
            self.position = (origin.0 - extents[0], origin.1 - extents[2]);
        }
        #[cfg(feature = "a11y")]
        self.access.bounds(origin, w, h, extents);
        let scale = c
            .output(Some(Rect::new(
                origin.0 as _,
                origin.1 as _,
                w as _,
                h as _,
            )))
            .scale;
        self.doc.close_popups();
        if self.scale != scale {
            self.popup = None;
            self.pointer.tips.leave(&mut self.doc);
            self.pointer.end_scroll(&mut self.doc);
            self.scale = scale;
            self.chrome.invalidate();
            self.dirty = true;
            // A document and all of its auxiliary views use one DIP scale.
            for v in &mut self.dialogs {
                let (w, h) = v.surface.pixels()?;
                let size = v.surface.draw(|r| {
                    r.resize(w, h, scale)?;
                    Ok(r.size())
                })?;
                self.doc.set_view_size(v.root, size);
            }
        }
        let size = self.surface.draw(|r| {
            r.resize(w, h, scale)?;
            Ok(r.size())
        })?;
        if !self.maximized {
            self.restored = size;
        }
        if size != self.doc.viewport() {
            self.doc.set_viewport(size);
            self.dirty = true;
        }
        Ok(())
    }

    fn event(
        &mut self,
        win: Window,
        e: x::XEvent,
        protocols: x::Atom,
        delete: x::Atom,
        selection: &Selection,
    ) -> Result<(), String> {
        // SAFETY: each handled X event carries its target in XAnyEvent.
        let id = unsafe { e.any.window };
        let dialog = self.dialog_for(id);
        if matches!(
            e.get_type(),
            x::ButtonPress
                | x::ButtonRelease
                | x::MotionNotify
                | x::KeyPress
                | x::KeyRelease
                | x::FocusIn
                | x::ClientMessage
        ) && let Some(top) = self.modal()
            && top.surface.window != id
        {
            if matches!(e.get_type(), x::ButtonPress | x::FocusIn | x::ClientMessage) {
                top.surface.conn.activate(top.surface.window);
            }
            return Ok(());
        }
        let doc = &mut self.doc;
        let view = dialog.map(|i| self.dialogs[i].root);
        if matches!(e.get_type(), x::FocusOut | x::UnmapNotify) {
            self.pointer.end_scroll(doc);
            self.pointer.tips.leave(doc);
        } else if e.get_type() == x::KeyPress {
            self.pointer.tips.dismiss(doc);
        }
        if matches!(
            e.get_type(),
            x::ButtonPress | x::ButtonRelease | x::MotionNotify
        ) {
            doc.set_pointer_view(view);
        }
        // SAFETY: union members are read only for their X event tags.
        unsafe {
            match e.get_type() {
                x::Expose if let Some(i) = dialog => {
                    let v = &mut self.dialogs[i];
                    v.surface.view(doc, v.root, true)?;
                }
                x::MapNotify if dialog.is_some() => {
                    if self.modal().is_none_or(|v| v.surface.window == id) {
                        self.surface.conn.activate(id);
                    }
                }
                x::UnmapNotify | x::PropertyNotify if dialog.is_some() => {}
                x::ConfigureNotify if let Some(i) = dialog => {
                    doc.close_popups();
                    let v = &mut self.dialogs[i];
                    let (w, h) = (e.configure.width, e.configure.height);
                    v.bounds(w, h);
                    let size = v.surface.draw(|r| {
                        r.resize(w, h, self.scale)?;
                        Ok(r.size())
                    })?;
                    doc.set_view_size(v.root, size);
                }
                x::Expose => self.exposed = true,
                x::MapNotify => {
                    self.visible = true;
                    self.exposed = true;
                }
                x::UnmapNotify => {
                    doc.close_popups();
                    self.visible = false;
                }
                x::PropertyNotify
                    if e.property.atom == self.surface.conn.atom(c"_NET_WM_STATE") =>
                {
                    let c = &self.surface.conn;
                    let state = c.read32(self.surface.window, e.property.atom, x::XA_ATOM);
                    self.chrome.invalidate();
                    self.maximized = state.contains(&c.atom(c"_NET_WM_STATE_MAXIMIZED_VERT"))
                        && state.contains(&c.atom(c"_NET_WM_STATE_MAXIMIZED_HORZ"));
                }
                x::ConfigureNotify => {
                    self.configure(e.configure.width, e.configure.height)?;
                }
                x::ClientMessage
                    if e.client_message.message_type == protocols
                        && e.client_message.data.get_long(0) as x::Atom == delete =>
                {
                    if let Some(root) = view {
                        doc.view_close_requested(root);
                    } else if window::close_requested(win, doc) {
                        win.close()
                    }
                }
                x::FocusIn => {
                    self.focused = Some(id);
                    self.focus_changed = true;
                }
                x::FocusOut if self.focused == Some(id) => {
                    doc.close_popups();
                    self.pressed.fill(false);
                    self.focused = None;
                    self.chrome.cancel();
                    self.focus_changed = true;
                }
                x::MotionNotify => {
                    if self.pointer.scrolling()
                        || view.is_some()
                        || !self.chrome.motion(
                            doc,
                            &self.surface,
                            e.motion,
                            self.scale,
                            self.maximized,
                        )
                    {
                        self.pointer.motion(doc, e.motion, self.scale, Some(win))
                    } else {
                        self.pointer.tips.leave(doc);
                    }
                }
                x::LeaveNotify if doc.pointer_view() == view => {
                    self.pointer.tips.leave(doc);
                    if view.is_none() {
                        self.chrome.leave();
                    }
                    doc.pointer_left();
                }
                x::ButtonPress | x::ButtonRelease => {
                    if self.pointer.scrolling()
                        || view.is_some()
                        || !self.chrome.button(
                            doc,
                            &self.surface,
                            win,
                            e.button,
                            self.scale,
                            self.maximized,
                        )
                    {
                        self.pointer.button(doc, e.button, self.scale, selection)
                    } else if e.get_type() == x::ButtonPress {
                        self.pointer.tips.dismiss(doc);
                    }
                }
                x::KeyPress | x::KeyRelease => input::keyboard(
                    &self.surface.conn,
                    doc,
                    e.key,
                    &mut self.pressed,
                    dialog.map_or(&mut self.ime, |i| &mut self.dialogs[i].ime),
                ),
                _ => {}
            }
        }
        self.sync_ime();
        Ok(())
    }
    fn frame(&mut self, win: Window) -> Result<i32, String> {
        let doc = &mut self.doc;
        // A transfer between the page and a child window is a single
        // document activation. Publish focus even if no style changed.
        let focus_changed = std::mem::take(&mut self.focus_changed);
        if focus_changed {
            self.chrome.invalidate();
            doc.set_window_active(self.focused.is_some());
        }
        // Input and script deadlines can pump independently between ticks.
        let now = Instant::now();
        self.pointer.tips.tick(doc, now);
        let tick = self.clock.tick(doc, now);
        let blink = self.caret.tick(doc, now);
        let pump = tick
            || blink
            || self.dirty
            || doc.needs_pump()
            || doc.next_timer_in().is_some_and(|t| t <= 0.);
        let stats = if pump {
            doc.pump_timed(&mut self.text)
        } else {
            Default::default()
        };
        let sync = self.sync_views()?;
        if (pump || sync) && self.chrome.sync(&mut self.doc, &self.surface) {
            self.doc.pump(&mut self.text);
            self.dirty = true;
        }
        let caption = std::mem::take(&mut self.chrome.dirty);
        if pump || sync || focus_changed || caption {
            self.sync_ime();
            let doc = &self.doc;
            for dialog in &mut self.dialogs {
                dialog.sync_theme(self.chrome.frame_dark(doc));
            }
            #[cfg(feature = "a11y")]
            {
                let active = self.focused.is_some();
                self.menus
                    .update_accessibility(doc, self.scale, active, &mut self.access);
                let focused = doc.focused().and_then(|n| doc.view_of(n));
                for v in &mut self.dialogs {
                    v.access.update(doc, self.scale, Some(v.root));
                    // The document can focus a field before MapNotify.
                    // Advertising it early sends AT-SPI keystrokes to the owner.
                    v.access
                        .focus(self.focused == Some(v.surface.window) && focused == Some(v.root));
                }
            }
            if sync || stats.views {
                self.pointer.tips.draw(doc)?;
                self.menus.draw(doc)?;
                for v in &mut self.dialogs {
                    v.surface.view(doc, v.root, false)?;
                }
            }
            if sync || self.dirty || stats.changed || caption {
                let damage = if self.dirty || sync {
                    None
                } else if caption && !stats.changed {
                    Some(self.chrome.strip(doc))
                } else if caption {
                    stats.damage.map(|rect| rect.union(self.chrome.strip(doc)))
                } else {
                    stats.damage
                };
                let active = self.focused == Some(self.surface.window);
                self.surface.retained(|surface, _| {
                    self.chrome
                        .draw(surface, doc, damage, active, self.maximized)
                })?;
                self.exposed = true;
                self.dirty = false;
            }
        }
        let doc = &mut self.doc;
        if let Some(req) = doc.take_pending_select_popup()
            && let Some(parent) = self
                .menus
                .parent(&self.surface, doc.view_of(req.anchor))
                .or_else(|| {
                    self.dialogs
                        .iter()
                        .find(|v| Some(v.root) == doc.view_of(req.anchor))
                        .map(|v| &v.surface)
                })
        {
            self.popup = crate::popup::Popup::open(parent, doc, req, self.scale, self.placement)?;
        }
        let cursor = self.chrome.cursor.unwrap_or_else(|| doc.cursor());
        if self.cursor != cursor || sync {
            self.surface.conn.cursor(self.surface.window, cursor);
            self.menus.cursor(cursor);
            for v in &self.dialogs {
                v.surface.conn.cursor(v.surface.window, cursor);
            }
            self.cursor = cursor;
        }
        if let Some(cmd) = doc.take_pending_chrome_command() {
            self.surface.conn.chrome(self.surface.window, win, cmd);
        }
        if let Some(t) = doc.take_title_change().and_then(|s| CString::new(s).ok()) {
            let c = &self.surface.conn;
            c.title(self.surface.window, &t);
        }
        if self.visible && self.exposed {
            let active = self.focused == Some(self.surface.window);
            self.surface.retained(|surface, reset| {
                if reset {
                    self.chrome
                        .draw(surface, doc, None, active, self.maximized)?;
                }
                surface.swap()
            })?;
            doc.frame_rendered(self.clock.pacing);
            self.exposed = false
        }
        let mut wait = doc
            .next_timer_in()
            .map_or(i32::MAX, |t| t.ceil().max(0.) as i32);
        if sync || doc.needs_pump() {
            wait = 0
        }
        if doc.animating() {
            wait = wait.min(
                (self
                    .clock
                    .next
                    .saturating_duration_since(Instant::now())
                    .as_secs_f64()
                    * 1000.)
                    .ceil() as i32,
            )
        }
        let now = Instant::now();
        self.caret
            .sync(doc, self.visible && self.focused.is_some(), now);
        Ok(wait
            .min(self.caret.timeout(now))
            .min(self.pointer.tips.timeout(now)))
    }
}

struct Host {
    initial: RefCell<Option<Surface>>,
    settings: crate::desktop::Settings,
    prefs: Cell<crate::desktop::Preferences>,
    #[cfg(feature = "clipboard-watch")]
    watch: crate::clipboard::Watch,
    #[cfg(feature = "system-drag-drop")]
    source: RefCell<crate::xdnd::Source>,
    #[cfg(feature = "system-drag-drop")]
    drop_target: RefCell<crate::xdnd::Receiver>,
    #[cfg(feature = "system-dialogs")]
    dialogs: crate::dialogs::Dialogs,
    ids: RefCell<HashMap<Window, x::Window>>,
    conn: Rc<Connection>,
    selection: Selection,
    protocols: x::Atom,
    ping: x::Atom,
    delete: x::Atom,
    views: RefCell<HashMap<Window, Rc<RefCell<View>>>>,
    done: Cell<bool>,
    failure: RefCell<Option<String>>,
    wake: UnixDatagram,
}
impl Host {
    fn new() -> Result<Self, String> {
        let conn = Connection::open()?;
        // SAFETY: request repeat presses without synthetic release events.
        unsafe {
            let mut supported = 0;
            (conn.x.XkbSetDetectableAutoRepeat)(conn.d, 1, &mut supported);
        }
        conn.refresh_monitors();
        // Validate GLX before consuming a document. Reuse this unmapped
        // drawable for the first window instead of creating a probe context.
        let initial = Surface::create(conn.clone(), "rwg", 1, 1, 1.)?;
        let (wake, tx) = UnixDatagram::pair().map_err(|e| e.to_string())?;
        for s in [&wake, &tx] {
            s.set_nonblocking(true).map_err(|e| e.to_string())?
        }
        let selection = Selection::new(conn.clone());
        host::set_clipboard(selection.clone());
        #[cfg(feature = "data-object")]
        selection.install();
        host::set_waker(move || {
            let _ = tx.send(&[1]);
        });
        let settings = crate::desktop::Settings::new();
        Ok(Self {
            initial: RefCell::new(Some(initial)),
            prefs: Cell::new(settings.read()),
            settings,
            #[cfg(feature = "system-dialogs")]
            dialogs: Default::default(),
            #[cfg(feature = "system-drag-drop")]
            source: Default::default(),
            #[cfg(feature = "system-drag-drop")]
            drop_target: Default::default(),
            ids: Default::default(),
            #[cfg(feature = "clipboard-watch")]
            watch: crate::clipboard::Watch::new(&selection),
            selection,
            protocols: conn.atom(c"WM_PROTOCOLS"),
            ping: conn.atom(c"_NET_WM_PING"),
            delete: conn.atom(c"WM_DELETE_WINDOW"),
            conn,
            views: Default::default(),
            done: Cell::new(false),
            failure: Default::default(),
            wake,
        })
    }
    fn view(&self, w: Window) -> Option<Rc<RefCell<View>>> {
        self.views.borrow().get(&w).cloned()
    }
    fn modal_child(&self, owner: Window) -> Option<Window> {
        self.views.borrow().iter().find_map(|(&w, v)| {
            let view = v.borrow();
            (view.modal && view.owner == Some(owner) && view.visible).then_some(w)
        })
    }
    fn events(&self) -> Result<(), String> {
        let (x, d) = (&self.conn.x, self.conn.d);
        // Bound event work so pointer motion cannot starve the next frame.
        for _ in 0..256 {
            // SAFETY: XPending guards XNextEvent. XAnyEvent provides the
            // common window field for the input/window events handled here.
            let (event, id) = unsafe {
                if (x.XPending)(d) == 0 {
                    break;
                }
                let mut e: x::XEvent = std::mem::zeroed();
                (x.XNextEvent)(d, &mut e);
                #[cfg(feature = "clipboard-watch")]
                if self.watch.event(e.get_type()) {
                    continue;
                }
                // EWMH pings test the whole event loop. Reply even when
                // input to the addressed parent is blocked by a modal view.
                if e.get_type() == x::ClientMessage
                    && e.client_message.format == 32
                    && e.client_message.message_type == self.protocols
                    && e.client_message.data.get_long(0) as x::Atom == self.ping
                    && e.client_message.window != self.conn.root()
                {
                    let root = self.conn.root();
                    self.conn.message(
                        root,
                        root,
                        c"WM_PROTOCOLS",
                        std::array::from_fn(|i| e.client_message.data.get_long(i)),
                    );
                    continue;
                }
                if self.conn.monitor_event(&e) {
                    self.conn.refresh_monitors();
                    let _guard = window::platform_enter();
                    for v in self.views.borrow().values() {
                        let mut v = v.borrow_mut();
                        let (w, h) = v.surface.pixels()?;
                        v.configure(w, h)?;
                    }
                    continue;
                }
                if e.get_type() == x::GenericEvent {
                    if let Some(Some(api)) = self.conn.present.get()
                        && let Some(event) = api.completion(&self.conn, &mut e)
                    {
                        for v in self.views.borrow().values() {
                            let mut v = v.borrow_mut();
                            if v.clock.display.as_mut().is_some_and(|s| s.complete(&event)) {
                                v.clock.next = Instant::now();
                                break;
                            }
                        }
                    }
                    continue;
                }
                if e.get_type() == x::MappingNotify {
                    (x.XRefreshKeyboardMapping)(&mut e.mapping);
                    continue;
                }
                if (x.XFilterEvent)(&mut e, 0) != 0 {
                    let _guard = window::platform_enter();
                    for v in self.views.borrow().values() {
                        let View {
                            ime, doc, dialogs, ..
                        } = &mut *v.borrow_mut();
                        ime.flush(doc, None);
                        for dialog in dialogs {
                            dialog.ime.flush(doc, None);
                        }
                    }
                    continue;
                }
                #[cfg(feature = "system-drag-drop")]
                if self.source.borrow().is_active() {
                    let _guard = window::platform_enter();
                    if self
                        .source
                        .borrow_mut()
                        .event(&self.conn, &self.selection, &e)
                    {
                        continue;
                    }
                }
                match e.get_type() {
                    x::SelectionClear => {
                        self.selection.clear(e.selection_clear.selection);
                        continue;
                    }
                    x::PropertyNotify => self.selection.advance(e.property),
                    x::DestroyNotify => self.selection.destroyed(e.destroy_window.window),
                    _ => {}
                }
                if e.get_type() == x::SelectionRequest {
                    self.selection.respond(e.selection_request);
                    continue;
                }
                (e, e.any.window)
            };
            let _guard = window::platform_enter();
            for (&win, v) in self.views.borrow().iter() {
                {
                    let mut view = v.borrow_mut();
                    let View {
                        popup,
                        menus,
                        pointer,
                        scale,
                        dialogs,
                        doc,
                        surface,
                        ..
                    } = &mut *view;
                    if event.get_type() == x::Expose && pointer.tips.expose(id, doc)? {
                        break;
                    }
                    if let Some(p) = popup
                        && (p.owns(id)
                            || (surface.window == id
                                || dialogs.iter().any(|d| d.surface.window == id))
                                && matches!(
                                    event.get_type(),
                                    x::KeyPress | x::KeyRelease | x::FocusOut | x::UnmapNotify
                                ))
                    {
                        if p.event(event, doc)? {
                            *popup = None;
                            if !matches!(event.get_type(), x::FocusOut | x::UnmapNotify) {
                                menus.restore_grab(doc);
                            }
                        }
                        if !matches!(event.get_type(), x::FocusOut | x::UnmapNotify) {
                            break;
                        }
                    }
                    if menus.event(id, event, doc, *scale, &self.selection, pointer)? {
                        view.sync_ime();
                        break;
                    }
                }
                if v.borrow().surface.window == id || v.borrow().dialog_for(id).is_some() {
                    if matches!(
                        event.get_type(),
                        x::ButtonPress
                            | x::ButtonRelease
                            | x::KeyPress
                            | x::KeyRelease
                            | x::MotionNotify
                            | x::ClientMessage
                            | x::FocusIn
                    ) && let Some(child) = self.modal_child(win)
                    {
                        if matches!(
                            event.get_type(),
                            x::ButtonPress | x::FocusIn | x::ClientMessage
                        ) {
                            self.focus(child);
                        }
                        break;
                    }
                    #[cfg(feature = "system-drag-drop")]
                    if event.get_type() == x::ClientMessage {
                        let scale = v.borrow().scale;
                        self.drop_target.borrow_mut().event(
                            &self.conn,
                            win,
                            scale,
                            &event,
                            &self.selection,
                            &self.source.borrow(),
                        );
                    }
                    let mut view = v.borrow_mut();
                    view.event(win, event, self.protocols, self.delete, &self.selection)?;
                    #[cfg(feature = "system-drag-drop")]
                    if event.get_type() == x::MotionNotify
                        && let Some(request) = view.pointer.request.take()
                    {
                        let scale = view.scale;
                        drop(view);
                        // SAFETY: the event was checked above.
                        let motion = unsafe { event.motion };
                        self.source.borrow_mut().start(
                            &self.conn,
                            &self.selection,
                            win,
                            motion,
                            scale,
                            request,
                        );
                        break;
                    }
                    // SAFETY: union fields are read only under their corresponding tags.
                    unsafe {
                        if (event.get_type() == x::ButtonRelease && event.button.button == 1
                            || event.get_type() == x::KeyRelease
                                && event.key.state & (x::ShiftMask | x::ControlMask) != 0)
                            && let Some(text) = view.doc.primary_selection()
                        {
                            self.selection.primary(&text);
                        }
                    }
                    break;
                }
            }
        }
        Ok(())
    }
    fn pump(&self) -> Result<(), String> {
        let mut fds = [self.conn.fd(), self.wake.as_raw_fd()].map(|fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        });
        loop {
            if let Some(err) = self.failure.borrow_mut().take() {
                return Err(err);
            }
            if self.done.get() {
                return Ok(());
            }
            #[cfg(feature = "system-dialogs")]
            {
                self.dialogs.drain();
                window::run_pending();
                if self.done.get() {
                    continue;
                }
            }
            self.events()?;
            let mut timeout = self.selection.timeout();
            #[cfg(feature = "clipboard-watch")]
            {
                timeout = timeout.min(self.watch.timeout(&self.selection));
            }
            #[cfg(feature = "system-drag-drop")]
            {
                let _guard = window::platform_enter();
                timeout = timeout.min(
                    self.source
                        .borrow_mut()
                        .timeout(&self.conn, &self.selection),
                );
            }
            {
                let _guard = window::platform_enter();
                for (&win, v) in self.views.borrow().iter() {
                    timeout = timeout.min(v.borrow_mut().frame(win)?);
                }
            }
            if self.done.get() || self.failure.borrow().is_some() {
                continue;
            }
            // SAFETY: both fds remain open throughout this poll. Check Xlib's
            // own queue after GL calls before waiting for socket activity.
            unsafe {
                if (self.conn.x.XPending)(self.conn.d) > 0 {
                    continue;
                }
                let status = self.settings.poll(&mut fds, timeout);
                if status < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() != std::io::ErrorKind::Interrupted {
                        return Err(err.to_string());
                    }
                }
                if status > 0 {
                    let prefs = self.settings.read();
                    let old = self.prefs.replace(prefs);
                    let _guard = window::platform_enter();
                    for v in self.views.borrow().values() {
                        let View { doc, chrome, .. } = &mut *v.borrow_mut();
                        prefs.apply(old, doc, Some(chrome));
                    }
                }
            }
            if fds[1].revents != 0 {
                while self.wake.recv(&mut [0u8; 16]).is_ok() {}
            }
        }
    }
}

impl Platform for Host {
    #[cfg(feature = "system-dialogs")]
    fn file_dialog(&self, w: Window, k: FileDialogKind, o: &FileDialogOptions) -> FileDialogResult {
        let id = self
            .ids
            .borrow()
            .get(&w)
            .copied()
            .ok_or(SystemDialogError::NotReady)?;
        crate::dialogs::choose(id, k, o, -1)
    }
    #[cfg(feature = "system-dialogs")]
    fn file_dialog_async(
        &self,
        w: Window,
        k: FileDialogKind,
        o: FileDialogOptions,
        done: FileDialogCompletion,
    ) {
        if let Some(id) = self.ids.borrow().get(&w).copied() {
            self.dialogs.start(w, id, k, o, done)
        } else {
            done(Err(SystemDialogError::NotReady))
        }
    }
    #[cfg(feature = "system-dialogs")]
    fn cancel_file_dialog(&self, w: Window) {
        self.dialogs.cancel(w);
    }
    fn prepare(&self, doc: &mut Document) {
        doc.set_dialog_views(true);
        doc.set_host_text_input(true)
    }
    fn open(&self, w: Window, doc: Document, spec: &WindowSpec) -> Result<(), String> {
        let owner = spec
            .owner
            .and_then(|w| self.view(w))
            .map(|v| v.borrow().surface.window);
        let v = View::new(
            self.conn.clone(),
            doc,
            spec,
            owner,
            self.initial.take(),
            self.prefs.get(),
        )
        .inspect_err(|e| *self.failure.borrow_mut() = Some(e.clone()))?;
        self.ids.borrow_mut().insert(w, v.surface.window);
        self.views.borrow_mut().insert(w, Rc::new(RefCell::new(v)));
        Ok(())
    }
    fn close(&self, w: Window) {
        self.ids.borrow_mut().remove(&w);
        let removed = self.views.borrow_mut().remove(&w);
        #[cfg(feature = "system-drag-drop")]
        if let Some(v) = &removed {
            self.source
                .borrow_mut()
                .close(&self.conn, &self.selection, v.borrow().surface.window);
            self.drop_target
                .borrow_mut()
                .close(v.borrow().surface.window);
        }
        let owner = removed.as_ref().and_then(|v| v.borrow().owner);
        drop(removed);
        if let Some(parent) = owner
            && self.view(parent).is_some_and(|v| v.borrow().visible)
        {
            self.focus(parent);
        }
        window::window_destroyed(w);
        host::purge_unused_resources()
    }
    fn show(&self, w: Window, show: bool) {
        if let Some(v) = self.view(w) {
            let id = v.borrow().surface.window;
            // SAFETY: view owns this XID on the host's display.
            unsafe {
                if show {
                    (self.conn.x.XMapRaised)(self.conn.d, id);
                } else {
                    (self.conn.x.XUnmapWindow)(self.conn.d, id);
                }
            }
        }
    }
    fn focus(&self, w: Window) {
        if let Some(child) = self.modal_child(w) {
            return self.focus(child);
        }
        if let Some(v) = self.view(w) {
            let id = v.borrow().surface.window;
            // SAFETY: map before setting focus.
            unsafe {
                (self.conn.x.XMapRaised)(self.conn.d, id);
                self.conn.activate(id);
            }
        }
    }
    fn placement(&self, w: Window) -> Option<WindowPlacement> {
        let v = self.view(w)?;
        let view = v.try_borrow().ok()?;
        view.visible.then(|| WindowPlacement {
            position: view.position,
            size: view.restored,
            maximized: view.maximized,
        })
    }
    fn with_document(
        &self,
        w: Window,
        f: &mut dyn FnMut(&mut Document),
    ) -> Result<(), WindowError> {
        let _guard = window::platform_enter();
        let v = self.view(w).ok_or(WindowError::Closed)?;
        let mut view = v.try_borrow_mut().map_err(|_| WindowError::Busy)?;
        f(&mut view.doc);
        Ok(())
    }
    fn quit(&self) {
        self.done.set(true)
    }
}

pub(crate) struct Session(Rc<Host>);
impl Session {
    pub fn connect() -> Result<Self, String> {
        crate::ime::init_locale();
        let host = if let Some(h) = ACTIVE.with_borrow(Weak::upgrade) {
            h
        } else {
            let h = Rc::new(Host::new()?);
            ACTIVE.set(Rc::downgrade(&h));
            h
        };
        Ok(Self(host))
    }
    pub fn run(self) -> Result<(), String> {
        let host = self.0;
        host.done.set(false);
        window::set_platform(host.clone());
        let result = host.pump();
        if host.views.borrow().is_empty() {
            host.selection.persist();
        }
        result
    }
}

thread_local! {static ACTIVE:RefCell<Weak<Host>>=const{RefCell::new(Weak::new())};}

/// Set a live X11 window's taskbar icon from tightly packed RGBA8 pixels.
/// Call on the UI thread after the window is mapped.
pub fn set_icon(window: Window, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let host = ACTIVE.with_borrow(Weak::upgrade).ok_or("no X11 host")?;
    let id = host
        .ids
        .borrow()
        .get(&window)
        .copied()
        .ok_or("no X11 window")?;
    let c = &host.conn;
    // SAFETY: the display is live and reports its limit in four-byte units.
    let max = unsafe { (c.x.XMaxRequestSize)(c.d) } as usize;
    if width == 0
        || height == 0
        || width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(4))
            .map(|n| n as usize)
            != Some(rgba.len())
        || rgba.len() / 4 + 32 > max
    {
        return Err("invalid or oversized icon".into());
    }
    let mut values = vec![width.into(), height.into()];
    values.extend(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .map(|p| libc::c_ulong::from(u32::from_be_bytes([p[3], p[0], p[1], p[2]]))),
    );
    c.property32(id, c.atom(c"_NET_WM_ICON"), x::XA_CARDINAL, &values);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_caret_respects_activity_focus_and_manual_animation() {
        let mut d = Document::new();
        d.load_html("<input id=a style='caret-blink-time:150ms'><input id=b style='caret-animation:manual'>");
        d.pump(&mut rwg_engine::CrudeText);
        d.set_focus(d.query("#a"), false);
        d.pump(&mut rwg_engine::CrudeText);
        let mut timer = CaretTimer::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        timer.sync(&d, true, start);
        assert_eq!(timer.timeout(start), 150);
        assert!(!timer.tick(&mut d, at(149)));
        d.text_input("x");
        assert!(!timer.tick(&mut d, at(150)));
        d.pump(&mut rwg_engine::CrudeText);
        timer.sync(&d, true, at(150));
        timer.sync(&d, true, at(250));
        assert_eq!(timer.timeout(at(250)), 50);
        assert!(timer.tick(&mut d, at(300)));
        timer.sync(&d, true, at(300));
        d.set_window_active(false);
        timer.sync(&d, true, at(310));
        assert_eq!(timer.timeout(at(310)), i32::MAX);
        d.set_window_active(true);
        timer.sync(&d, true, at(500));
        assert_eq!(timer.timeout(at(500)), 150);
        d.set_focus(d.query("#b"), false);
        d.pump(&mut rwg_engine::CrudeText);
        timer.sync(&d, true, at(510));
        assert_eq!(timer.timeout(at(510)), i32::MAX);
    }

    #[test]
    fn input_does_not_consume_or_postpone_timer_ticks() {
        let mut doc = Document::new();
        let mut clock = FrameClock::new(&mut doc, FramePacing::Vsync);
        let start = clock.next;
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(clock.pacing, FramePacing::Timer);
        assert!(!clock.tick(&mut doc, start));
        let count = Rc::new(Cell::new(0));
        let calls = count.clone();
        doc.animate(move |_, _| {
            calls.set(calls.get() + 1);
            true
        });
        assert!(clock.tick(&mut doc, start));
        doc.pump(&mut rwg_engine::CrudeText);
        assert!(!clock.tick(&mut doc, at(10)));
        doc.pump(&mut rwg_engine::CrudeText);
        assert_eq!(count.get(), 1);
        assert!(clock.tick(&mut doc, at(16)));
        doc.pump(&mut rwg_engine::CrudeText);
        assert!(clock.tick(&mut doc, at(75)));
        doc.pump(&mut rwg_engine::CrudeText);
        assert_eq!(count.get(), 3);
        assert!(!clock.tick(&mut doc, at(76)));
        assert_eq!(clock.next, at(91));
    }

    #[test]
    fn uncapped_animation_stops_when_callback_finishes() {
        let mut doc = Document::new();
        let mut clock = FrameClock::new(&mut doc, FramePacing::Uncapped);
        let start = clock.next;
        let mut first = true;
        doc.animate(move |_, _| std::mem::take(&mut first));
        for _ in 0..2 {
            assert!(clock.tick(&mut doc, start));
            doc.pump(&mut rwg_engine::CrudeText);
        }
        assert!(!clock.tick(&mut doc, start));
    }

    #[test]
    #[ignore = "requires X11"]
    fn resource_dpi_changes_live_document_and_target() {
        if crate::scale_override().is_some() {
            return;
        }
        let host = Rc::new(Host::new().unwrap());
        ACTIVE.set(Rc::downgrade(&host));
        window::set_platform(host.clone());
        let w = Window::builder().size(360., 240.).html("<input>").open();
        window::run_pending();
        let view = host.view(w).unwrap();
        let mut v = view.borrow_mut();
        let c = &host.conn;
        // Put the resource database on our own window to leave the user's
        // root properties untouched. Exercise the same parser as xrdb.
        let id = v.surface.window;
        let (width, height) = v.surface.pixels().unwrap();
        for (resource, scale) in [("Xft.dpi: 144\n", 1.5), ("Xft.dpi: 192\n", 2.), ("", 1.)] {
            // SAFETY: Xlib copies this exact number of bytes.
            unsafe {
                (c.x.XChangeProperty)(
                    c.d,
                    id,
                    x::XA_RESOURCE_MANAGER,
                    x::XA_STRING,
                    8,
                    x::PropModeReplace,
                    resource.as_ptr(),
                    resource.len() as _,
                );
            }
            c.read_monitors(id);
            v.configure(width, height).unwrap();
            let size = Size::new(width as f32 / scale, height as f32 / scale);
            assert_eq!(v.doc.viewport(), size);
            assert_eq!(v.surface.draw(|r| Ok(r.size())).unwrap(), size);
            assert_eq!(v.restored, size);
            v.frame(w).unwrap();
        }
        drop(v);
        w.close();
        window::run_pending();
    }

    #[test]
    #[ignore = "requires X11"]
    fn display_ticks_and_watchdog() {
        let host = Rc::new(Host::new().unwrap());
        ACTIVE.set(Rc::downgrade(&host));
        window::set_platform(host.clone());
        let w = Window::builder().size(180., 120.).html("clock").open();
        window::run_pending();
        let view = host.view(w).unwrap();
        if view.borrow().clock.display.is_some() {
            view.borrow_mut().doc.animate(|_, _| true);
            let start = Instant::now();
            let mut timings = Vec::new();
            for _ in 0..5 {
                let mut v = view.borrow_mut();
                let View {
                    doc, clock, text, ..
                } = &mut *v;
                assert!(clock.tick(doc, Instant::now()));
                doc.pump(text);
                assert!(!clock.tick(doc, Instant::now()));
                drop(v);
                while view.borrow().clock.display.as_ref().unwrap().pending {
                    assert!(start.elapsed() < Duration::from_secs(2));
                    host.events().unwrap();
                    std::thread::sleep(Duration::from_millis(1));
                }
                timings.push(start.elapsed());
            }
            eprintln!("X Present notifications: {timings:?}");
            let mut v = view.borrow_mut();
            let View { doc, clock, .. } = &mut *v;
            assert!(clock.tick(doc, Instant::now()));
            assert!(clock.tick(doc, clock.next));
            assert_eq!(clock.pacing, FramePacing::Timer);
        } else {
            assert_eq!(view.borrow().clock.pacing, FramePacing::Timer);
        }
        w.close();
        window::run_pending();
    }

    #[test]
    #[ignore = "requires an isolated X11 server for the popup pointer grab"]
    fn owned_windows_and_select() {
        if std::env::var("RWG_CI_DISPLAY").as_deref() != Ok("managed") {
            return;
        }
        let host = Rc::new(Host::new().unwrap());
        ACTIVE.set(Rc::downgrade(&host));
        window::set_platform(host.clone());
        let parent = Window::builder()
            .title("owner")
            .html("<select id=s><option value=a>A</option><option value=b>B</option></select>")
            .open();
        let child = Window::builder()
            .owner(parent)
            .modal()
            .html("dialog")
            .open();
        window::run_pending();
        let c = &host.conn;
        let id = host.ids.borrow()[&parent];
        assert_eq!(host.modal_child(parent), Some(child));
        let protocols = c.read32(id, host.protocols, x::XA_ATOM);
        assert!(protocols.contains(&host.delete) && protocols.contains(&host.ping));
        assert_eq!(
            c.read32(
                host.ids.borrow()[&child],
                c.atom(c"WM_TRANSIENT_FOR"),
                x::XA_WINDOW
            ),
            [id]
        );
        child.close();
        window::run_pending();
        assert_eq!(host.modal_child(parent), None);
        set_icon(parent, 1, 1, &[1, 2, 3, 255]).unwrap();
        assert_eq!(
            c.read32(id, c.atom(c"_NET_WM_ICON"), x::XA_CARDINAL),
            [1, 1, 0xff010203]
        );
        {
            let view = host.view(parent).unwrap();
            let View {
                doc,
                surface,
                scale,
                text,
                ..
            } = &mut *view.borrow_mut();
            doc.pump(text);
            let select = doc.query("#s").unwrap();
            doc.set_focus(Some(select), true);
            doc.key_down(
                rwg_engine::NamedKey::Enter,
                rwg_engine::Code::Enter,
                Default::default(),
                false,
            );
            let req = doc.take_pending_select_popup().unwrap();
            let mut popup =
                crate::popup::Popup::open(surface, doc, req, *scale, Default::default())
                    .unwrap()
                    .unwrap();
            // SAFETY: zero is a valid initial value for every XButtonEvent field.
            let mut click: x::XButtonEvent = unsafe { std::mem::zeroed() };
            click.type_ = x::ButtonPress;
            click.button = 1;
            click.x = 2;
            click.y = (42. * *scale) as i32;
            assert!(popup.event(click.into(), doc).unwrap());
            assert_eq!(doc.dom().get_attribute(select, "value"), Some("b"));
        }
        split_panels(&mut host.view(parent).unwrap().borrow_mut(), parent);
        dialog_windows(&mut host.view(parent).unwrap().borrow_mut(), parent);
        title_modes(&mut host.view(parent).unwrap().borrow_mut(), parent);
        tooltip_window(&mut host.view(parent).unwrap().borrow_mut(), parent);
        parent.close();
        window::run_pending();
        assert!(host.views.borrow().is_empty());
    }

    fn tooltip_window(view: &mut View, window: Window) {
        let c = view.surface.conn.clone();
        view.doc
            .load_html("<div title='Smoke tip' style='height:48px'>Hover</div>");
        view.frame(window).unwrap();
        let p = rwg_geom::Point::new(24., 24.);
        view.doc.pointer_moved(p, Default::default(), 0);
        let (x, y) = c.origin(view.surface.window);
        let screen = rwg_geom::Point::new(x as f32 + p.x * view.scale, y as f32 + p.y * view.scale);
        view.pointer.tips.motion(
            &mut view.doc,
            screen,
            Instant::now() - Duration::from_secs(1),
        );
        view.frame(window).unwrap();
        let tip = view.pointer.tips.window_id().unwrap();
        assert_eq!(
            c.read32(tip, c.atom(c"_NET_WM_WINDOW_TYPE"), x::XA_ATOM),
            [c.atom(c"_NET_WM_WINDOW_TYPE_TOOLTIP")]
        );
        assert_eq!(
            c.read32(tip, c.atom(c"WM_TRANSIENT_FOR"), x::XA_WINDOW),
            [view.surface.window]
        );
        view.doc.load_html("<p>Replacement</p>");
        view.frame(window).unwrap();
        assert!(view.pointer.tips.window_id().is_none());
    }

    fn title_modes(view: &mut View, window: Window) {
        let c = view.surface.conn.clone();
        let id = view.surface.window;
        let hints = c.atom(c"_MOTIF_WM_HINTS");
        for title in [
            "<title>Plain</title>",
            "<title><span role=label>Custom</span></title>",
            "<title type=system><span role=label>System</span></title>",
            "<title>Plain again</title>",
        ] {
            view.doc.load_html(title);
            view.frame(window).unwrap();
            let data = c.read32(id, hints, hints);
            if title.contains("role=label") {
                assert_eq!(data, [2, 0, 0, 0, 0]);
            } else {
                assert!(data.is_empty());
            }
            view.doc.set_title("Updated");
            view.frame(window).unwrap();
            // SAFETY: XFetchName returns a NUL-terminated Xlib allocation.
            unsafe {
                let mut name = std::ptr::null_mut();
                assert_ne!((c.x.XFetchName)(c.d, id, &mut name), 0);
                let matches = std::ffi::CStr::from_ptr(name) == c"Updated";
                (c.x.XFree)(name.cast());
                assert!(matches);
            }
        }
    }

    fn dialog_windows(view: &mut View, window: Window) {
        use rwg_value::Value;
        view.doc.load_html(
            "<style>html{color-scheme:dark}html.light{color-scheme:light}</style>\
             <button id=back>Open</button><dialog id=a title=Outer><button id=next>Next</button></dialog>\
             <dialog id=b title=Inner><input id=field></dialog>",
        );
        view.frame(window).unwrap();
        let opener = view.doc.query("#back");
        view.doc.set_focus(opener, true);
        let open = |v: &mut View, selector: &str, parent| {
            let root = v.doc.query(selector).unwrap();
            let options = Value::Map(vec![(Value::string("window"), Value::Bool(true))]);
            v.doc
                .invoke(root, "showModal", &[options])
                .unwrap()
                .unwrap();
            v.frame(window).unwrap();
            let d = v.modal().unwrap();
            assert_eq!(d.root, root);
            let id = d.surface.window;
            let c = &d.surface.conn;
            assert_eq!(
                c.read32(id, c.atom(c"WM_TRANSIENT_FOR"), x::XA_WINDOW),
                [parent]
            );
            assert!(
                c.read32(id, c.atom(c"_NET_WM_STATE"), x::XA_ATOM)
                    .contains(&c.atom(c"_NET_WM_STATE_MODAL"))
            );
            assert!(v.doc.view_display_list(root).is_some());
            id
        };
        let page = view.surface.window;
        let outer = open(view, "#a", page);
        let inner = open(view, "#b", outer);
        let c = view.surface.conn.clone();
        let check_theme = |expected: &[u8]| {
            for id in [outer, inner] {
                // This helper consumes the property. A scheme change must set it again.
                let (ty, _, value) =
                    crate::clipboard::property(&c, id, c.atom(c"_GTK_THEME_VARIANT"), 16).unwrap();
                assert_eq!(ty, c.atom(c"UTF8_STRING"));
                assert_eq!(value, expected);
            }
        };
        check_theme(b"dark");
        let html = view.doc.query("html").unwrap();
        view.doc.set_attribute(html, "class", "light");
        view.frame(window).unwrap();
        check_theme(b"light");
        assert_eq!(view.doc.focused(), view.doc.query("#field"));
        for expected in [view.doc.query("#next"), opener] {
            let root = view.modal().unwrap().root;
            view.doc.view_close_requested(root);
            view.frame(window).unwrap();
            assert_eq!(view.doc.focused(), expected);
        }
        assert!(view.dialogs.is_empty());
        open(view, "#a", page);
        view.doc.load_html("<p>Replacement</p>");
        view.frame(window).unwrap();
        assert!(view.dialogs.is_empty());
    }

    // Use the managed display from the select test. Both exercise the one
    // X11 pointer grab and must never compete for it in parallel tests.
    fn split_panels(view: &mut View, window: Window) {
        use rwg_engine::{Code, NamedKey};
        view.doc.load_html(
            "<button id=b type=split menu=m>More</button>\
             <menu popup id=m role=dialog><button id=c type=split menu=n>Child</button></menu>\
             <menu popup id=n role=dialog><input id=field autofocus></menu>",
        );
        view.frame(window).unwrap();
        let open = |v: &mut View, selector| {
            let button = v.doc.query(selector).unwrap();
            v.doc.set_focus(Some(button), true);
            v.doc
                .key_down(NamedKey::F4, Code::F4, Default::default(), false);
            v.frame(window).unwrap();
            let (owner, root, _) = v.doc.popup().unwrap();
            assert_eq!(owner, button);
            let surface = v.menus.parent(&v.surface, Some(root)).unwrap();
            let parent = v.menus.parent(&v.surface, v.doc.view_of(button)).unwrap();
            let c = &surface.conn;
            assert_eq!(
                c.read32(surface.window, c.atom(c"WM_TRANSIENT_FOR"), x::XA_WINDOW),
                [parent.window]
            );
            assert!(v.doc.view_display_list(root).is_some());
            root
        };
        let outer = open(view, "#b");
        let inner = open(view, "#c");
        assert_eq!(view.doc.focused(), view.doc.query("#field"));
        assert_eq!(view.doc.popup_parent(inner), Some(outer));
        view.doc.text_input("abc");
        for (root, owner) in [(inner, "#c"), (outer, "#b")] {
            view.doc
                .key_down(NamedKey::Escape, Code::Escape, Default::default(), false);
            view.frame(window).unwrap();
            assert!(view.menus.parent(&view.surface, Some(root)).is_none());
            assert_eq!(view.doc.focused(), view.doc.query(owner));
        }
        let field = view.doc.query("#field").unwrap();
        assert_eq!(view.doc.dom().get_attribute(field, "value"), Some("abc"));
        open(view, "#b");
        view.doc.load_html("<p>Replacement page</p>");
        view.frame(window).unwrap();
        assert!(view.menus.parent(&view.surface, Some(outer)).is_none());
    }
}

#[cfg(all(test, feature = "system-drag-drop"))]
mod drag_tests;
