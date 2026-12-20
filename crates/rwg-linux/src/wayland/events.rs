use super::*;
use rwg_engine::MouseButton;
use sctk::{
    compositor::CompositorHandler,
    output::OutputHandler,
    registry::ProvidesRegistryState,
    seat::{
        Capability, SeatHandler,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers as Keys, RawModifiers},
        pointer::{
            AxisScroll, CursorIcon, PointerEvent, PointerEventKind, PointerHandler, ThemeSpec,
        },
    },
    shell::xdg::window::{WindowConfigure, WindowHandler},
    shm::ShmHandler,
};
use wayland_client::protocol::{
    wl_output::{Transform, WlOutput},
    wl_pointer::WlPointer,
    wl_seat::WlSeat,
};
type Q = QueueHandle<State>;

impl CompositorHandler for State {
    fn scale_factor_changed(&mut self, _: &Connection, _: &Q, s: &WlSurface, factor: i32) {
        self.host.with_surface(s, false, |_, v| {
            v.factor = factor.max(1);
            v.resize = true
        })
    }
    fn transform_changed(&mut self, _: &Connection, _: &Q, _: &WlSurface, _: Transform) {}
    fn frame(&mut self, _: &Connection, _: &Q, s: &WlSurface, _: u32) {
        self.host.with_surface(s, false, |_, v| v.waiting = false)
    }
    fn surface_enter(&mut self, _: &Connection, _: &Q, _: &WlSurface, _: &WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &Q, _: &WlSurface, _: &WlOutput) {}
}
impl WindowHandler for State {
    fn request_close(&mut self, _: &Connection, _: &Q, w: &XdgWindow) {
        self.host.with_surface(w.wl_surface(), true, |id, v| {
            if window::close_requested(id, &mut v.doc) {
                id.close()
            }
        })
    }
    fn configure(&mut self, _: &Connection, _: &Q, w: &XdgWindow, c: WindowConfigure, _: u32) {
        self.host.with_surface(w.wl_surface(), false, |_, v| {
            let mut size = v.logical;
            if let Some(width) = c.new_size.0 {
                size.0 = width.get() as i32
            }
            if let Some(height) = c.new_size.1 {
                size.1 = height.get() as i32
            }
            v.resize |= !v.configured || size != v.logical;
            v.configured = true;
            v.logical = size;
            v.maximized = c.is_maximized();
        });
    }
}
impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output
    }
    fn new_output(&mut self, _: &Connection, _: &Q, _: WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &Q, _: WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &Q, _: WlOutput) {}
}
impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}
impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }
    fn new_seat(&mut self, _: &Connection, _: &Q, _: WlSeat) {}
    fn remove_seat(&mut self, _: &Connection, _: &Q, _: WlSeat) {}
    fn new_capability(&mut self, _: &Connection, q: &Q, seat: WlSeat, c: Capability) {
        match c {
            Capability::Keyboard if self.keyboard.is_none() => {
                match self.seat.get_keyboard_with_repeat(
                    q,
                    &seat,
                    None,
                    self.handle.clone(),
                    Box::new(|state, _, key| state.key(key, true, true)),
                ) {
                    Ok(k) => self.keyboard = Some(k),
                    Err(e) => eprintln!("Wayland keyboard: {e}"),
                }
            }
            Capability::Pointer if self.pointer.is_none() => {
                let cursor = self.host.compositor.create_surface(q);
                match self.seat.get_pointer_with_theme(
                    q,
                    &seat,
                    self.shm.wl_shm(),
                    cursor,
                    ThemeSpec::default(),
                ) {
                    Ok(p) => self.pointer = Some(p),
                    Err(e) => eprintln!("Wayland pointer: {e}"),
                }
            }
            _ => {}
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &Q, _: WlSeat, c: Capability) {
        match c {
            Capability::Keyboard => {
                if let Some(k) = self.keyboard.take() {
                    k.release()
                }
                self.focused = None;
                self.mods = Default::default();
            }
            Capability::Pointer => {
                self.pointer = None;
                self.buttons = 0;
            }
            _ => {}
        }
    }
}
impl State {
    fn key(&self, e: KeyEvent, down: bool, repeat: bool) {
        if let Some(s) = &self.focused {
            self.host.with_surface(s, true, |_, v| {
                send_key(&mut v.doc, e, self.mods, down, repeat);
            });
        }
    }
}
fn send_key(doc: &mut Document, e: KeyEvent, m: Modifiers, down: bool, repeat: bool) {
    let key = crate::input::key(e.keysym.raw());
    // Wayland delivers evdev scan codes. The shared mapping uses XKB positions.
    let code = crate::input::code(e.raw_code + 8, &key);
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
impl KeyboardHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &Q,
        _: &WlKeyboard,
        s: &WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
        self.focused = Some(s.clone());
        self.host.with_surface(s, true, |_, v| {
            v.doc.set_window_active(true);
        });
    }
    fn leave(&mut self, _: &Connection, _: &Q, _: &WlKeyboard, s: &WlSurface, _: u32) {
        self.focused = None;
        self.mods = Default::default();
        self.host.with_surface(s, false, |_, v| {
            v.doc.set_window_active(false);
        });
    }
    fn press_key(&mut self, _: &Connection, _: &Q, _: &WlKeyboard, _: u32, e: KeyEvent) {
        self.key(e, true, false)
    }
    fn repeat_key(&mut self, _: &Connection, _: &Q, _: &WlKeyboard, _: u32, e: KeyEvent) {
        self.key(e, true, true)
    }
    fn release_key(&mut self, _: &Connection, _: &Q, _: &WlKeyboard, _: u32, e: KeyEvent) {
        self.key(e, false, false)
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &Q,
        _: &WlKeyboard,
        _: u32,
        m: Keys,
        _: RawModifiers,
        _: u32,
    ) {
        self.mods = Modifiers {
            ctrl: m.ctrl,
            shift: m.shift,
            alt: m.alt,
            meta: m.logo,
            alt_graph: false,
        };
    }
}
fn axis(a: AxisScroll, scale: f32) -> f32 {
    if a.value120 != 0 {
        a.value120 as f32 * 0.4
    } else if a.discrete != 0 {
        a.discrete as f32 * 48.
    } else {
        a.absolute as f32 * scale
    }
}
impl PointerHandler for State {
    fn pointer_frame(&mut self, c: &Connection, _: &Q, _: &WlPointer, events: &[PointerEvent]) {
        use PointerEventKind::*;
        for e in events {
            self.host.with_surface(&e.surface, true, |_, v| {
                let scale = v.factor as f32 / v.scale;
                let p =
                    rwg_geom::Point::new(e.position.0 as f32 * scale, e.position.1 as f32 * scale);
                let m = self.mods;
                match e.kind {
                    Enter { .. } | Motion { .. } => {
                        if matches!(e.kind, Enter { .. })
                            && let Some(ptr) = &self.pointer
                        {
                            let _ = ptr.set_cursor(c, CursorIcon::Default);
                        }
                        v.doc.pointer_moved(p, m, self.buttons);
                    }
                    Leave { .. } => {
                        v.doc.pointer_left();
                        self.buttons = 0;
                    }
                    Press { button, .. } | Release { button, .. } => {
                        let (b, bit) = match button {
                            0x110 => (MouseButton::Left, 1),
                            0x111 => (MouseButton::Right, 2),
                            0x112 => (MouseButton::Middle, 4),
                            0x113 => (MouseButton::Back, 8),
                            0x114 => (MouseButton::Forward, 16),
                            _ => return,
                        };
                        if matches!(e.kind, Press { .. }) {
                            self.buttons |= bit;
                            v.doc.pointer_down(p, b, m);
                        } else {
                            self.buttons &= !bit;
                            v.doc.pointer_up(p, b, m);
                        }
                    }
                    Axis {
                        horizontal,
                        vertical,
                        ..
                    } => {
                        let (mut dx, mut dy) = (axis(horizontal, scale), axis(vertical, scale));
                        if m.shift && dx == 0. {
                            std::mem::swap(&mut dx, &mut dy)
                        }
                        v.doc.wheel_notched(p, dx, dy, m);
                    }
                }
            });
        }
    }
}
impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    sctk::registry_handlers![OutputState, SeatState,];
}
sctk::delegate_compositor!(State);
sctk::delegate_output!(State);
sctk::delegate_shm!(State);
sctk::delegate_seat!(State);
sctk::delegate_keyboard!(State);
sctk::delegate_pointer!(State);
sctk::delegate_xdg_shell!(State);
sctk::delegate_xdg_window!(State);
sctk::delegate_registry!(State);

#[cfg(test)]
mod tests {
    use super::*;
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
            (30, Keysym::a, Some("a")),
            (48, Keysym::b, Some("b")),
            (105, Keysym::Left, None),
            (18, Keysym::eacute, Some("\u{e9}")),
        ] {
            for down in [true, false] {
                send_key(
                    &mut d,
                    KeyEvent {
                        raw_code,
                        keysym,
                        time: 0,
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
