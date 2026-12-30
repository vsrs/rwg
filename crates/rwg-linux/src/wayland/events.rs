use super::*;
use rwg_engine::MouseButton;
use wayland_client::{WEnum::Value, delegate_noop};
type Q = QueueHandle<State>;
delegate_noop!(State:ignore wl_compositor::WlCompositor);
delegate_noop!(State:ignore wl_shm::WlShm);
delegate_noop!(State:ignore decorations::ZxdgDecorationManagerV1);
impl Dispatch<decoration::ZxdgToplevelDecorationV1, WlSurface> for State {
    fn event(
        s: &mut Self,
        d: &decoration::ZxdgToplevelDecorationV1,
        e: decoration::Event,
        wl: &WlSurface,
        _: &Connection,
        _: &Q,
    ) {
        if let decoration::Event::Configure { mode: Value(mode) } = e {
            s.host.with_surface(wl, false, |_, v| {
                if v.window.decoration.as_ref() == Some(d) {
                    v.pending_server = Some(mode == decoration::Mode::ServerSide);
                }
            });
        }
    }
}

impl State {
    pub(super) fn global(
        &mut self,
        registry: &wl_registry::WlRegistry,
        name: u32,
        interface: &str,
        version: u32,
    ) {
        let q = &self.host.qh;
        match interface {
            "wl_output" => {
                self.outputs
                    .insert(name, (registry.bind(name, version.min(3), q, ()), 1));
            }
            "wl_seat" if self.seat.is_none() => {
                let seat = registry.bind(name, version.min(8), q, ());
                self.clipboard.seat(&seat);
                self.seat = Some((name, seat));
            }
            _ => {}
        }
    }
    fn scales(&self) {
        for view in self.host.views.borrow().values() {
            let mut view = view.borrow_mut();
            view.outputs
                .retain(|o| self.outputs.values().any(|(output, _)| output == o));
            let factor = self
                .outputs
                .values()
                .filter(|(o, _)| view.outputs.contains(o))
                .map(|(_, f)| *f)
                .max()
                .unwrap_or(1);
            if factor != view.factor {
                view.factor = factor;
                view.resize = true
            }
        }
    }
}
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        s: &mut Self,
        r: &wl_registry::WlRegistry,
        e: wl_registry::Event,
        globals: &GlobalListContents,
        _: &Connection,
        _: &Q,
    ) {
        match e {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => s.global(r, name, &interface, version),
            wl_registry::Event::GlobalRemove { name } => {
                if let Some((o, _)) = s.outputs.remove(&name) {
                    if o.version() >= 3 {
                        o.release()
                    }
                    s.scales()
                }
                if s.seat.as_ref().is_some_and(|(id, _)| *id == name) {
                    s.capabilities(wl_seat::Capability::empty());
                    #[cfg(feature = "system-drag-drop")]
                    s.drags.cancel();
                    s.clipboard.disconnect();
                    let (_, seat) = s.seat.take().unwrap();
                    if seat.version() >= 5 {
                        seat.release()
                    }
                    for g in globals.clone_list() {
                        if g.interface == "wl_seat" {
                            s.global(r, g.name, &g.interface, g.version)
                        }
                    }
                }
            }
            _ => {}
        }
    }
}
impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        s: &mut Self,
        o: &wl_output::WlOutput,
        e: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &Q,
    ) {
        if let wl_output::Event::Scale { factor } = e
            && let Some((_, f)) = s.outputs.values_mut().find(|(output, _)| output == o)
        {
            *f = factor.max(1);
            s.scales()
        }
    }
}
impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn event(s: &mut Self, wl: &WlSurface, e: wl_surface::Event, _: &(), _: &Connection, _: &Q) {
        s.host.with_surface(wl, false, |_, v| match e {
            wl_surface::Event::Enter { output } => {
                if !v.outputs.contains(&output) {
                    v.outputs.push(output)
                }
            }
            wl_surface::Event::Leave { output } => v.outputs.retain(|o| o != &output),
            _ => {}
        });
        s.scales()
    }
}
impl Dispatch<wl_callback::WlCallback, WlSurface> for State {
    fn event(
        s: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        wl: &WlSurface,
        _: &Connection,
        _: &Q,
    ) {
        s.host.with_surface(wl, false, |_, v| v.waiting = false)
    }
}
impl Dispatch<xdg_wm_base::XdgWmBase, ()> for State {
    fn event(
        _: &mut Self,
        b: &xdg_wm_base::XdgWmBase,
        e: xdg_wm_base::Event,
        _: &(),
        _: &Connection,
        _: &Q,
    ) {
        if let xdg_wm_base::Event::Ping { serial } = e {
            b.pong(serial)
        }
    }
}
impl Dispatch<xdg_surface::XdgSurface, WlSurface> for State {
    fn event(
        s: &mut Self,
        x: &xdg_surface::XdgSurface,
        e: xdg_surface::Event,
        wl: &WlSurface,
        _: &Connection,
        _: &Q,
    ) {
        if let xdg_surface::Event::Configure { serial } = e {
            s.host.with_surface(wl, false, |_, v| {
                x.ack_configure(serial);
                if !v.visible {
                    return;
                }
                // Decoration and toplevel events form one atomic configure.
                v.resize |= !v.configured;
                v.configured = true;
                if let Some(server) = v.pending_server.take() {
                    let old = v.chrome.inset();
                    if v.chrome.server_decorated(server, &v.doc) {
                        let scale =
                            crate::scale_override().unwrap_or(v.factor as f32) / v.factor as f32;
                        let delta = ((v.chrome.inset() - old) * scale).round() as i32;
                        v.normal.1 = v.normal.1.saturating_add(delta).max(1);
                        if !v.maximized {
                            v.logical = v.normal;
                        }
                        v.resize = true;
                    }
                }
                if let Some(Configure {
                    width: w,
                    height: h,
                    maximized: max,
                    active,
                }) = v.pending.take()
                {
                    let fallback = if max { v.logical } else { v.normal };
                    let size = (
                        if w > 0 { w } else { fallback.0 },
                        if h > 0 { h } else { fallback.1 },
                    );
                    v.resize |= size != v.logical;
                    v.logical = size;
                    if !max {
                        v.normal = size;
                    }
                    if max != v.maximized || active != v.active {
                        v.chrome.invalidate();
                    }
                    v.maximized = max;
                    v.active = active;
                    v.doc.set_window_active(active);
                }
            })
        }
    }
}
impl Dispatch<xdg_toplevel::XdgToplevel, WlSurface> for State {
    fn event(
        s: &mut Self,
        _: &xdg_toplevel::XdgToplevel,
        e: xdg_toplevel::Event,
        wl: &WlSurface,
        _: &Connection,
        _: &Q,
    ) {
        match e {
            xdg_toplevel::Event::Close => s.host.with_surface(wl, true, |id, v| {
                if window::close_requested(id, &mut v.doc) {
                    id.close()
                }
            }),
            xdg_toplevel::Event::Configure {
                width,
                height,
                states,
            } => s.host.with_surface(wl, false, |_, v| {
                let max = states
                    .as_chunks::<4>()
                    .0
                    .contains(&(xdg_toplevel::State::Maximized as u32).to_ne_bytes());
                let active = states
                    .as_chunks::<4>()
                    .0
                    .contains(&(xdg_toplevel::State::Activated as u32).to_ne_bytes());
                v.pending = Some(Configure {
                    width,
                    height,
                    maximized: max,
                    active,
                })
            }),
            _ => {}
        }
    }
}
#[derive(Default)]
pub(super) struct Input {
    focus: Option<WlSurface>,
    pub(super) lost_focus: bool,
    hover: Option<WlSurface>,
    pos: (f64, f64),
    buttons: u8,
    enter: u32,
    press: u32,
    cursor: Option<rwg_engine::CursorIcon>,
    pub(super) mods: Modifiers,
    rate: i32,
    delay: i32,
    repeat: Option<(u32, Instant)>,
    scroll: ScrollFrame,
}
impl State {
    fn blur(&mut self) {
        self.input.mods = Default::default();
        self.input.repeat = None;
        self.xkb.reset();
        self.input.lost_focus |= self.input.focus.take().is_some();
    }
    fn leave(&mut self) {
        #[cfg(feature = "system-drag-drop")]
        self.drags.pointer_left();
        self.input.buttons = 0;
        self.input.scroll = Default::default();
        if let Some(wl) = self.input.hover.take() {
            self.host.with_surface(&wl, false, |_, v| {
                v.chrome.cancel();
                v.doc.pointer_left();
            })
        }
    }
    fn capabilities(&mut self, c: wl_seat::Capability) {
        let Some((_, seat)) = &self.seat else { return };
        let seat = seat.clone();
        if c.contains(wl_seat::Capability::Keyboard) {
            if self.keyboard.is_none() {
                self.keyboard = Some(seat.get_keyboard(&self.host.qh, ()));
                self.input.rate = 25;
                self.input.delay = 600;
            }
        } else if let Some(k) = self.keyboard.take() {
            self.blur();
            self.xkb.clear();
            if k.version() >= 3 {
                k.release()
            }
        }
        if c.contains(wl_seat::Capability::Pointer) {
            if self.pointer.is_none() {
                self.pointer = Some(seat.get_pointer(&self.host.qh, ()))
            }
        } else if let Some(p) = self.pointer.take() {
            self.leave();
            if p.version() >= 3 {
                p.release()
            }
        }
    }
    fn key(&mut self, raw: u32, down: bool, repeat: bool) {
        let Some(wl) = &self.input.focus else { return };
        if !down && self.input.repeat.is_some_and(|(key, _)| key == raw) {
            self.input.repeat = None
        }
        let Some((sym, text, repeats)) = self.xkb.key(raw, down, repeat) else {
            return;
        };
        if down && repeats && self.input.rate > 0 && !repeat {
            self.input.repeat = Some((
                raw,
                Instant::now() + Duration::from_millis(self.input.delay.max(0) as u64),
            ));
        }
        self.host.with_surface(wl, true, |_, v| {
            send_key(
                &mut v.doc,
                KeyEvent {
                    raw_code: raw,
                    keysym: xkeysym::Keysym::new(sym),
                    utf8: Some(text),
                },
                self.input.mods,
                down,
                repeat,
            )
        })
    }
    pub(super) fn repeat(&mut self) -> Option<Duration> {
        let (raw, mut when) = self.input.repeat?;
        let now = Instant::now();
        if now >= when {
            when = now + Duration::from_secs_f64(1. / self.input.rate.clamp(1, 1000) as f64);
            self.input.repeat = Some((raw, when));
            self.key(raw, true, true);
        }
        Some(when.saturating_duration_since(now))
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        s: &mut Self,
        seat: &wl_seat::WlSeat,
        e: wl_seat::Event,
        _: &(),
        _: &Connection,
        _: &Q,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: Value(c),
        } = e
            && s.seat.as_ref().is_some_and(|(_, a)| a == seat)
        {
            s.capabilities(c)
        }
    }
}
impl Dispatch<WlKeyboard, ()> for State {
    fn event(s: &mut Self, k: &WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Connection, _: &Q) {
        use wl_keyboard::Event::*;
        if s.keyboard.as_ref() != Some(k) {
            return;
        }
        match e {
            Keymap { format, fd, size } => {
                s.input.repeat = None;
                if format == Value(wl_keyboard::KeymapFormat::XkbV1) {
                    if let Err(e) = s.xkb.keymap(fd, size) {
                        eprintln!("Wayland keymap: {e}")
                    }
                } else {
                    s.xkb.clear()
                }
            }
            Enter {
                surface, serial, ..
            } => {
                s.clipboard.serial(serial);
                s.input.lost_focus = false;
                s.input.focus = Some(surface);
            }
            Leave { .. } => s.blur(),
            Key {
                key,
                state: Value(state),
                serial,
                ..
            } => {
                s.clipboard.serial(serial);
                s.key(key, state == wl_keyboard::KeyState::Pressed, false)
            }
            Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                s.input.mods = s
                    .xkb
                    .modifiers(mods_depressed, mods_latched, mods_locked, group)
            }
            RepeatInfo { rate, delay } => {
                s.input.repeat = None;
                s.input.rate = rate;
                s.input.delay = delay
            }
            _ => {}
        }
    }
}
struct KeyEvent {
    raw_code: u32,
    keysym: xkeysym::Keysym,
    utf8: Option<String>,
}
fn send_key(doc: &mut Document, e: KeyEvent, m: Modifiers, down: bool, repeat: bool) {
    let key = crate::keyboard::key(e.keysym.raw());
    let code = crate::keyboard::code(e.raw_code, &key);
    if down {
        doc.key_down(key, code, m, repeat);
        if let Some(t) = e
            .utf8
            .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
            && !m.ctrl
            && !m.meta
            && !m.alt
            && !doc.last_key_default_prevented()
        {
            doc.text_input(&t);
        }
    } else {
        doc.key_up(key, code, m);
    }
}
#[derive(Default, Copy, Clone)]
struct Axis {
    absolute: f64,
    discrete: i32,
    value120: i32,
}
impl Axis {
    fn value(self, scale: f32) -> f32 {
        if self.value120 != 0 {
            self.value120 as f32 * 0.4
        } else if self.discrete != 0 {
            self.discrete as f32 * 48.
        } else {
            self.absolute as f32 * scale
        }
    }
}
#[derive(Default)]
struct ScrollFrame {
    axes: [Axis; 2],
    source: Option<wl_pointer::AxisSource>,
}
impl ScrollFrame {
    // Smooth only whole wheel steps. A finger gesture already supplies
    // intermediate positions, so restarting an easing curve loses motion.
    fn continuous(&self) -> bool {
        use wl_pointer::AxisSource::{Continuous, Finger};
        matches!(self.source, Some(Finger | Continuous))
            || self.axes.iter().any(|a| a.value120 % 120 != 0)
    }
    fn axis(&mut self, axis: wl_pointer::Axis) -> &mut Axis {
        &mut self.axes[usize::from(axis == wl_pointer::Axis::VerticalScroll)]
    }
}
enum PointerEvent {
    Motion,
    Scroll(ScrollFrame),
    Button {
        button: u32,
        down: bool,
        serial: u32,
        time: u32,
    },
}
impl State {
    fn scroll_frame(&mut self) {
        let frame = std::mem::take(&mut self.input.scroll);
        self.deliver(PointerEvent::Scroll(frame))
    }
    fn deliver(&mut self, event: PointerEvent) {
        use crate::chrome::Action;
        let Some((_, seat)) = &self.seat else { return };
        let input = &mut self.input;

        let Some(wl) = &input.hover else { return };
        let mut cursor = None;
        #[cfg(feature = "system-drag-drop")]
        let mut request = None;
        self.host.with_surface(wl, true, |id, v| {
            let scale = v.factor as f32 / v.scale;
            let p = rwg_geom::Point::new(input.pos.0 as f32 * scale, input.pos.1 as f32 * scale);
            let m = input.mods;
            let captured = v.doc.pointer_capture_element().is_some();
            let x = input.pos.0.round() as i32;
            let y = input.pos.1.round() as i32;
            let body = rwg_geom::Point::new(p.x, p.y - v.chrome.inset());
            match event {
                PointerEvent::Scroll(frame) => {
                    let axes = frame.axes;
                    if body.y < 0. && !captured {
                        return;
                    }
                    let (mut dx, mut dy) = (axes[0].value(scale), axes[1].value(scale));
                    if m.shift && dx == 0. {
                        std::mem::swap(&mut dx, &mut dy)
                    }
                    if dx != 0. || dy != 0. {
                        if frame.continuous() {
                            v.gesture |= v.doc.wheel(body, dx, dy, m);
                        } else {
                            v.doc.wheel_notched(body, dx, dy, m);
                        }
                    }
                }
                PointerEvent::Button {
                    button,
                    down,
                    serial,
                    time,
                } => {
                    if !captured {
                        if button == 0x110 {
                            if down {
                                input.press = serial;
                            }
                            match v.chrome.left(&v.doc, p, v.maximized, down, (time, x, y)) {
                                Action::Client => (),
                                Action::Handled => return,
                                Action::Resize(dir) => {
                                    use xdg_toplevel::ResizeEdge::*;
                                    let edge = [
                                        TopLeft,
                                        Top,
                                        TopRight,
                                        Right,
                                        BottomRight,
                                        Bottom,
                                        BottomLeft,
                                        Left,
                                    ][dir as usize];
                                    v.window.top.resize(seat, serial, edge);
                                    return;
                                }
                                Action::Command(cmd) => {
                                    v.window.command(id, v.maximized, cmd);
                                    return;
                                }
                            }
                        } else if down && button == 0x111 && v.chrome.draggable(&v.doc, p) {
                            v.window.top.show_window_menu(seat, serial, x, y);
                            return;
                        }
                        if down && body.y < 0. {
                            return;
                        }
                    }
                    let (b, bit) = match button {
                        0x110 => (MouseButton::Left, 1),
                        0x111 => (MouseButton::Right, 2),
                        0x112 => (MouseButton::Middle, 4),
                        0x113 => (MouseButton::Back, 8),
                        0x114 => (MouseButton::Forward, 16),
                        _ => return,
                    };
                    if down {
                        input.buttons |= bit;
                        rwg_engine::frame_mark!("down", x, y, 0, 0);
                        v.doc.pointer_down(body, b, m);
                        rwg_engine::frame_mark!("handled", 0, 0, 0, 0);
                    } else {
                        if input.buttons & bit == 0 {
                            return;
                        }
                        input.buttons &= !bit;
                        rwg_engine::frame_mark!("up", x, y, 0, 0);
                        v.doc.pointer_up(body, b, m);
                        rwg_engine::frame_mark!("handled", 0, 0, 0, 0);
                    }
                }
                PointerEvent::Motion => {
                    if v.chrome.drag(x, y, 1. / scale).is_some() {
                        v.window.top._move(seat, input.press);
                        return;
                    }
                    if !v.chrome.tracks_motion(&mut v.doc, p, v.maximized) {
                        #[cfg(feature = "system-drag-drop")]
                        if input.buttons & 1 != 0 {
                            let (_, drag) = v.doc.drag_pointer_moved(
                                id,
                                body,
                                m,
                                input.buttons,
                                rwg_geom::Point::new(4., 4.),
                            );
                            request = drag.map(|drag| (id, wl.clone(), input.press, drag));
                            return;
                        }
                        rwg_engine::frame_mark!("motion", x, y, 0, 0);
                        v.doc.pointer_moved(body, m, input.buttons);
                        rwg_engine::frame_mark!("handled", 0, 0, 0, 0);
                    }
                    cursor = Some(v.chrome.cursor.unwrap_or_else(|| {
                        if body.y < 0. {
                            rwg_engine::CursorIcon::Default
                        } else {
                            v.doc.cursor()
                        }
                    }));
                }
            }
        });
        #[cfg(feature = "system-drag-drop")]
        if let Some((id, origin, serial, request)) = request {
            input.buttons &= !1;
            self.start_drag(id, origin, serial, request);
            return;
        }
        if let Some(icon) = cursor
            && input.cursor != cursor
        {
            input.cursor = cursor;
            self.set_cursor(icon);
        }
    }

    fn set_cursor(&mut self, icon: rwg_engine::CursorIcon) {
        use rwg_engine::CursorIcon::*;
        let Some(p) = &self.pointer else { return };
        let serial = self.input.enter;
        let name = match icon {
            Default => "left_ptr",
            Pointer => "hand2",
            Text => "xterm",
            Wait | Progress => "watch",
            Help => "question_arrow",
            Crosshair => "crosshair",
            Move => "fleur",
            NotAllowed => "not-allowed",
            EwResize => "ew-resize",
            NsResize => "ns-resize",
            NeswResize => "nesw-resize",
            NwseResize => "nwse-resize",
            Hidden => {
                p.set_cursor(serial, None, 0, 0);
                return;
            }
        };
        let cursor = match self.theme.get_cursor(name) {
            Some(c) => c,
            None => {
                let Some(c) = self.theme.get_cursor("left_ptr") else {
                    return;
                };
                c
            }
        };
        let image = &cursor[0];
        let (x, y) = image.hotspot();
        p.set_cursor(serial, Some(&self.cursor), x as i32, y as i32);
        self.cursor.attach(Some(image), 0, 0);
        self.cursor.damage(0, 0, i32::MAX, i32::MAX);
        self.cursor.commit();
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        s: &mut Self,
        p: &wl_pointer::WlPointer,
        e: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &Q,
    ) {
        use wl_pointer::Event::*;
        if s.pointer.as_ref() != Some(p) {
            return;
        }
        match e {
            Enter {
                surface,
                surface_x,
                surface_y,
                serial,
            } => {
                s.input.hover = Some(surface);
                s.input.pos = (surface_x, surface_y);
                s.input.enter = serial;
                s.input.cursor = None;
                s.deliver(PointerEvent::Motion)
            }
            Motion {
                surface_x,
                surface_y,
                ..
            } => {
                s.input.pos = (surface_x, surface_y);
                s.deliver(PointerEvent::Motion)
            }
            Button {
                button,
                state: Value(state),
                serial,
                time,
            } => {
                s.clipboard.serial(serial);
                #[cfg(feature = "system-drag-drop")]
                if button == 0x110 && state == wl_pointer::ButtonState::Released {
                    s.drags.button_released();
                }
                s.deliver(PointerEvent::Button {
                    button,
                    down: state == wl_pointer::ButtonState::Pressed,
                    serial,
                    time,
                })
            }
            Leave { .. } => s.leave(),
            Axis {
                axis: Value(a),
                value,
                ..
            } => {
                s.input.scroll.axis(a).absolute += value;
                if p.version() < 5 {
                    s.scroll_frame()
                }
            }
            AxisSource {
                axis_source: Value(source),
            } => s.input.scroll.source = Some(source),
            AxisDiscrete {
                axis: Value(a),
                discrete,
            } => s.input.scroll.axis(a).discrete += discrete,
            AxisValue120 {
                axis: Value(a),
                value120,
            } => s.input.scroll.axis(a).value120 += value120,
            Frame => s.scroll_frame(),
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_source_and_resolution_are_frame_local() {
        use wl_pointer::AxisSource::{Continuous, Finger, Wheel};
        let mut frame = ScrollFrame::default();
        for source in [Finger, Continuous] {
            frame.source = Some(source);
            frame.axes[1].absolute = -2.5;
            let gesture = std::mem::take(&mut frame);
            assert!(gesture.continuous());
            assert_eq!(gesture.axes[1].value(2.), -5.);
            assert!(!frame.continuous());
            assert_eq!(frame.axes[1].value(1.), 0.);
        }
        frame.source = Some(Wheel);
        frame.axes[1].discrete = 1;
        assert!(!frame.continuous());
        frame.axes[1].value120 = 240;
        assert_eq!(frame.axes[1].value(2.), 96.);
        assert!(!frame.continuous());
        frame.axes[0].value120 = -30;
        assert!(frame.continuous());
        assert_eq!(frame.axes[0].value(1.), -12.);
    }
    #[test]
    fn focused_input_uses_composed_utf8_and_arrow_position() {
        let mut d = Document::new();
        d.set_host_text_input(true);
        d.set_viewport(Size::new(300., 200.));
        d.load_html("<input>");
        d.pump(&mut rwg_engine::CrudeText);
        let id = d.query("input").unwrap();
        d.set_focus(Some(id), true);
        for (raw_code, keysym, text) in [
            (30, xkeysym::Keysym::a, Some("a")),
            (48, xkeysym::Keysym::b, Some("b")),
            (105, xkeysym::Keysym::Left, None),
            (18, xkeysym::Keysym::eacute, Some("\u{e9}")),
        ] {
            for down in [true, false] {
                send_key(
                    &mut d,
                    KeyEvent {
                        raw_code,
                        keysym,
                        utf8: text.map(str::to_owned),
                    },
                    Modifiers::default(),
                    down,
                    false,
                );
            }
        }
        assert_eq!(d.dom().get_attribute(id, "value"), Some("a\u{e9}b"));
    }
}
